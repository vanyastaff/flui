//! [`Recorder`]: a view that records the lifecycle calls of the element at its
//! position (ADR-0400 §5).
//!
//! A test asks "was this subtree destroyed and made again?", "did the provider
//! update rebuild this reader?" or "what did a build at this position see?". A
//! [`Recorder`] answers all three without a view written for the test: it sits
//! where the view under observation sits, builds that view as its only child,
//! records each lifecycle call its own element receives into a [`Recording`]
//! the test keeps, and runs the hooks the test gave it with the context of the
//! call. The pattern is masonry's `Recorder` widget
//! (`masonry_testing/src/recorder_widget.rs`).

use std::cell::RefCell;
use std::rc::Rc;

use crate::context::{BuildContext, LifecycleContext};
use crate::element::ElementKind;
use crate::view::{BoxedView, StatefulView, View, ViewState};

/// One lifecycle call a [`Recorder`]'s element received.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Record {
    /// `create_state` ran: the element is new, or its state was dropped after
    /// a failed `create_state` or `init_state` and is made again.
    StateCreated,
    /// `did_change_dependencies` ran: an inherited value a read at this
    /// position depends on changed, or the element was reactivated under
    /// ancestors it read.
    DependenciesChanged,
    /// The parent handed the element a new [`Recorder`] (`did_update_view`).
    ViewUpdated,
    /// `build` ran. The record is made before the build hook runs, so a build
    /// that fails in the hook is recorded.
    Built,
    /// The element left the tree, possibly to be reinserted (`deactivate`).
    Deactivated,
    /// The element was reinserted after a deactivation (`activate`).
    Activated,
    /// The element is removed for good and its state dropped (`dispose`).
    Disposed,
}

/// The records one or more [`Recorder`]s write, oldest first.
///
/// Clones share the records, so the test keeps one and hands another to each
/// recorder. Owner-thread only, like the element tree that writes it.
#[derive(Clone, Default)]
pub struct Recording {
    records: Rc<RefCell<Vec<Record>>>,
}

impl Recording {
    /// A recording with nothing in it.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every record so far, oldest first.
    #[must_use]
    pub fn records(&self) -> Vec<Record> {
        self.records.borrow().clone()
    }

    /// How many times `record` was made.
    #[must_use]
    pub fn count(&self, record: Record) -> usize {
        self.records
            .borrow()
            .iter()
            .filter(|made| **made == record)
            .count()
    }

    /// Appends `record`. The borrow ends before the caller runs a hook, so a
    /// hook may read the recording.
    fn push(&self, record: Record) {
        self.records.borrow_mut().push(record);
    }
}

impl std::fmt::Debug for Recording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.records.borrow().iter())
            .finish()
    }
}

type LifecycleHook = Rc<dyn Fn(&dyn LifecycleContext)>;
type BuildHook = Rc<dyn Fn(&dyn BuildContext)>;

/// Where a recorder's element records, and what it runs on each call. The
/// state keeps the latest view's, since `did_change_dependencies`,
/// `deactivate`, `activate` and `dispose` receive no view.
#[derive(Clone, Default)]
struct Hooks {
    recording: Recording,
    on_create_state: Option<LifecycleHook>,
    on_dependencies_changed: Option<LifecycleHook>,
    on_build: Option<BuildHook>,
}

/// A stateful view that builds `V` as its only child and records its own
/// element's lifecycle calls into a [`Recording`].
///
/// Its element is created, moved, deactivated and disposed with the child, so
/// its [`Record::StateCreated`] count says whether the child's subtree was
/// made again. It builds when its parent hands it a new `Recorder` and when a
/// signal or an inherited value its build hook read changes. The child is the
/// allocation the recorder was made with: a build of the same recorder, or of
/// a clone of it, hands that allocation on, so the child is not built again; a
/// `Recorder::new` around a new child value updates the child.
///
/// ```rust,ignore
/// let recording = Recording::new();
/// let reads = Rc::new(Cell::new(None));
/// let view = Recorder::new(Leaf, &recording).on_build({
///     let reads = Rc::clone(&reads);
///     move |ctx| reads.set(ctx.depend_on::<Theme, _>(|theme| theme.color))
/// });
/// // mount `view` under a `Theme`, update the theme, build again
/// assert_eq!(recording.count(Record::Built), 2);
/// ```
pub struct Recorder<V> {
    child: Rc<V>,
    hooks: Hooks,
}

impl<V> Clone for Recorder<V> {
    fn clone(&self) -> Self {
        Self {
            child: Rc::clone(&self.child),
            hooks: self.hooks.clone(),
        }
    }
}

impl<V> std::fmt::Debug for Recorder<V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Recorder")
            .field("recording", &self.hooks.recording)
            .finish_non_exhaustive()
    }
}

impl<V: View> Recorder<V> {
    /// A recorder that builds `child` and records into `recording`.
    #[must_use]
    pub fn new(child: V, recording: &Recording) -> Self {
        Self {
            child: Rc::new(child),
            hooks: Hooks {
                recording: recording.clone(),
                ..Hooks::default()
            },
        }
    }

    /// Runs `hook` in `create_state`, after the call is recorded: where a test
    /// acquires a signal, a writer source or a capability at this position,
    /// so it is bound before the first build (ADR-0078).
    #[must_use]
    pub fn on_create_state(mut self, hook: impl Fn(&dyn LifecycleContext) + 'static) -> Self {
        self.hooks.on_create_state = Some(Rc::new(hook));
        self
    }

    /// Runs `hook` in `did_change_dependencies`, after the call is recorded.
    #[must_use]
    pub fn on_dependencies_changed(
        mut self,
        hook: impl Fn(&dyn LifecycleContext) + 'static,
    ) -> Self {
        self.hooks.on_dependencies_changed = Some(Rc::new(hook));
        self
    }

    /// Runs `hook` in each `build`, after the call is recorded and before the
    /// child is handed back: what it reads (a signal, an inherited value, an
    /// ancestor) subscribes this recorder's element, as a view's own build
    /// would. A panic in `hook` fails the build.
    #[must_use]
    pub fn on_build(mut self, hook: impl Fn(&dyn BuildContext) + 'static) -> Self {
        self.hooks.on_build = Some(Rc::new(hook));
        self
    }
}

impl<V: View> View for Recorder<V> {
    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }
}

impl<V: View> StatefulView for Recorder<V> {
    type State = RecorderState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> RecorderState {
        self.hooks.recording.push(Record::StateCreated);
        if let Some(hook) = &self.hooks.on_create_state {
            hook(ctx);
        }
        RecorderState {
            hooks: self.hooks.clone(),
        }
    }
}

/// The state of a [`Recorder`]: the latest recorder's recording and hooks.
pub struct RecorderState {
    hooks: Hooks,
}

impl std::fmt::Debug for RecorderState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecorderState")
            .field("recording", &self.hooks.recording)
            .finish_non_exhaustive()
    }
}

impl<V: View> ViewState<Recorder<V>> for RecorderState {
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.hooks.recording.push(Record::DependenciesChanged);
        if let Some(hook) = &self.hooks.on_dependencies_changed {
            hook(ctx);
        }
    }

    fn build(&self, view: &Recorder<V>, ctx: &dyn BuildContext) -> impl crate::IntoView {
        view.hooks.recording.push(Record::Built);
        if let Some(hook) = &view.hooks.on_build {
            hook(ctx);
        }
        // The same allocation each build: the child keeps its identity, so a
        // build of the recorder alone does not build the child again.
        BoxedView::from_shared(Rc::clone(&view.child) as Rc<dyn View>)
    }

    fn did_update_view(&mut self, _old_view: &Recorder<V>, new_view: &Recorder<V>) {
        self.hooks = new_view.hooks.clone();
        self.hooks.recording.push(Record::ViewUpdated);
    }

    fn deactivate(&mut self) {
        self.hooks.recording.push(Record::Deactivated);
    }

    fn activate(&mut self) {
        self.hooks.recording.push(Record::Activated);
    }

    fn dispose(&mut self) {
        self.hooks.recording.push(Record::Disposed);
    }
}
