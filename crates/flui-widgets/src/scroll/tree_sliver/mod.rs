//! [`TreeSliver`]: a lazy list of a tree's visible rows, each set in by its depth, whose nodes
//! expand and collapse with their rows sliding in and out as one block.
//!
//! One owner holds the tree's expansion: the set of nodes the application wants expanded, the
//! roster of visible rows, and the animation of each block that is revealing or hiding. A
//! toggle edits the roster at once (an expansion inserts the node's visible descendants, asking
//! the source for its children then and not before) and starts the block's animation; a
//! collapse keeps the block's rows until its animation ends, and the build that follows removes
//! them. A second toggle of a node while its block animates turns the animation back from where
//! it is. When a block's rows leave the roster, every animation of a block inside them is
//! dropped with them, so no hidden row keeps a running clock.
//!
//! Each row carries its node's key, so its element and state follow the node when rows are
//! inserted or removed above it, and publishes the semantics of a tree item: its level, its
//! position among its siblings and, when it has children, whether it is expanded.

mod roster;

use std::any::Any;
use std::cell::RefCell;
#[expect(
    clippy::disallowed_types,
    reason = "a set keyed by the application's tree nodes"
)]
use std::collections::HashSet;
use std::fmt;
use std::hash::Hash;
use std::num::NonZeroU32;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationStatus, DrivenController, Vsync, VsyncUpdate,
};
use flui_foundation::panic::{Outbox, commit};
use flui_foundation::{Subscription, ValueKey, ViewKey};
use flui_objects::{MAX_TREE_REVEALS, TreeIndentation, TreeReveal};
use flui_semantics::{SemanticsRole, SetSize};
use flui_view::element::{SemanticSetMapping, SliverTree, SliverTreeConfig};
use flui_view::environment::VsyncScope;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView, StatelessView};
use flui_view::{BoxedView, IntoView, RebuildHandle, RebuildReason, ViewExt, ViewState};

pub use self::roster::TreeRowExtent;
use self::roster::{Roster, Row};
use crate::semantics::Semantics;

/// How long a block takes to reveal or hide when the tree names no duration.
pub const DEFAULT_TREE_TOGGLE_DURATION: Duration = Duration::from_millis(150);

/// Where a [`TreeSliver`] reads its tree: the roots, and a node's children when it expands.
///
/// A node is a value the application chooses (an id, a path), compared and hashed to find its
/// row and its expansion, and turned into each row's key. A node appears once in the tree.
///
/// A source that breaks this, or whose children never end, is shown, not followed: a node listed
/// again below itself or twice in one walk is shown without its children, and a tree shows at
/// most 1,048,576 (2^20) rows. Both refusals are logged.
pub trait TreeNodeSource: 'static {
    /// One node of the tree.
    type Node: Clone + Eq + Hash + fmt::Debug + 'static;

    /// The nodes at the top level, in order.
    fn roots(&self) -> Vec<Self::Node>;

    /// The children of `node`, in order. Asked when `node` expands, and not before.
    fn children(&self, node: &Self::Node) -> Vec<Self::Node>;

    /// Whether `node` has children to show, so its row offers to expand.
    fn has_children(&self, node: &Self::Node) -> bool;

    /// Whether `node` starts expanded.
    fn is_initially_expanded(&self, _node: &Self::Node) -> bool {
        false
    }
}

/// What a [`TreeSliver`] hands the builder of a row.
#[derive(Clone, Debug)]
pub struct TreeRow<N: Clone + Eq + Hash + fmt::Debug + 'static> {
    /// The row's node.
    pub node: N,
    /// How deep the row lies: 0 for a root.
    pub depth: usize,
    /// Whether the node is expanded, or expanding.
    pub is_expanded: bool,
    /// Whether the node has children to show.
    pub has_children: bool,
    /// The controller of the tree, for a row that toggles its node.
    pub controller: TreeSliverController<N>,
}

/// Why a [`TreeSliverController`] command did nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TreeCommandError {
    /// No [`TreeSliver`] holds the controller.
    #[error("no tree sliver holds this controller")]
    Detached,
    /// The tree was changing its rows when the command arrived: a command from code the tree
    /// runs while it holds its state (a node source, a node's `Drop`).
    #[error("the tree is changing its rows; the command arrived from code it runs")]
    Busy,
}

/// Expands and collapses the nodes of the [`TreeSliver`] that holds it.
///
/// A tree with no controller of its own makes one, which each row's [`TreeRow`] carries. A
/// controller drives one tree, the first live one given it: a second tree given it while the
/// first lives logs the refusal and makes a controller of its own.
pub struct TreeSliverController<N> {
    model: Rc<RefCell<Weak<RefCell<Model<N>>>>>,
}

impl<N> Clone for TreeSliverController<N> {
    fn clone(&self) -> Self {
        Self {
            model: Rc::clone(&self.model),
        }
    }
}

impl<N> fmt::Debug for TreeSliverController<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeSliverController")
            .field("attached", &(self.model.borrow().strong_count() > 0))
            .finish()
    }
}

impl<N> PartialEq for TreeSliverController<N> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.model, &other.model)
    }
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> Default for TreeSliverController<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> TreeSliverController<N> {
    /// A controller no tree holds yet.
    #[must_use]
    pub fn new() -> Self {
        Self {
            model: Rc::new(RefCell::new(Weak::new())),
        }
    }

    /// Runs `command` on the model of the tree that holds this controller, then releases what
    /// the command retired: a node's or an animation's `Drop` is code the tree does not own, so
    /// it runs once the model's state is committed and its borrow released (ADR-0287).
    ///
    /// # Panics
    ///
    /// Resumes the first panic of `command` or of a released value, once every retired value is
    /// released.
    fn with_model<R>(
        &self,
        command: impl FnOnce(&mut Model<N>) -> R,
    ) -> Result<R, TreeCommandError> {
        let model = self
            .model
            .borrow()
            .upgrade()
            .ok_or(TreeCommandError::Detached)?;
        if model.try_borrow_mut().is_err() {
            return Err(TreeCommandError::Busy);
        }
        Ok(commit(&model, |model, outbox| {
            let answer = command(model);
            model.release_into(outbox);
            answer
        }))
    }

    /// Expands `node` when it is collapsed and collapses it when it is expanded. A node with no
    /// children is left as it is.
    ///
    /// # Errors
    ///
    /// [`TreeCommandError`] when no tree holds the controller or the tree is busy.
    pub fn toggle(&self, node: &N) -> Result<(), TreeCommandError> {
        self.with_model(|model| model.toggle(node))
    }

    /// Expands `node`, when it has children and is collapsed.
    ///
    /// # Errors
    ///
    /// [`TreeCommandError`] when no tree holds the controller or the tree is busy.
    pub fn expand(&self, node: &N) -> Result<(), TreeCommandError> {
        self.with_model(|model| {
            if !model.expanded.contains(node) {
                model.toggle(node);
            }
        })
    }

    /// Collapses `node`, when it is expanded.
    ///
    /// # Errors
    ///
    /// [`TreeCommandError`] when no tree holds the controller or the tree is busy.
    pub fn collapse(&self, node: &N) -> Result<(), TreeCommandError> {
        self.with_model(|model| {
            if model.expanded.contains(node) {
                model.toggle(node);
            }
        })
    }

    /// Whether `node` is expanded, or expanding.
    ///
    /// # Errors
    ///
    /// [`TreeCommandError`] when no tree holds the controller or the tree is busy.
    pub fn is_expanded(&self, node: &N) -> Result<bool, TreeCommandError> {
        self.with_model(|model| model.expanded.contains(node))
    }

    /// Attaches this controller to the tree whose model is `model`, unless another live tree
    /// holds it: a controller drives one tree.
    fn attach(&self, model: &Rc<RefCell<Model<N>>>) -> Attachment {
        let mut held = self.model.borrow_mut();
        if let Some(other) = held.upgrade()
            && !Rc::ptr_eq(&other, model)
        {
            return Attachment::HeldByAnotherTree;
        }
        *held = Rc::downgrade(model);
        Attachment::Attached
    }

    /// `controller` attached to the tree whose model is `model`, or, when another live tree
    /// holds it or there is none, a controller of the tree's own.
    fn attached(controller: Option<Self>, model: &Rc<RefCell<Model<N>>>) -> Self {
        if let Some(controller) = controller {
            match controller.attach(model) {
                Attachment::Attached => return controller,
                Attachment::HeldByAnotherTree => tracing::error!(
                    "a TreeSliverController drives the first tree that holds it; a second tree \
                     given it uses a controller of its own"
                ),
            }
        }
        let own = Self::new();
        let _fresh = own.attach(model);
        own
    }

    fn detach(&self, model: &Rc<RefCell<Model<N>>>) {
        let mut held = self.model.borrow_mut();
        if std::ptr::eq(held.as_ptr(), Rc::as_ptr(model)) {
            *held = Weak::new();
        }
    }
}

/// What attaching a controller to a tree did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
enum Attachment {
    /// The tree holds the controller.
    Attached,
    /// Another live tree holds the controller, which stays with it.
    HeldByAnotherTree,
}

/// A block that reveals or hides: its node, the clock that drives it, the clock as the render
/// object samples it, and the watch that rebuilds the tree when the clock settles.
struct Reveal<N> {
    node: N,
    driver: DrivenController,
    progress: Rc<dyn Animation<f64>>,
    _settles: Subscription,
}

/// The most rows a tree shows. A walk of the source stops there and logs the refusal: a source
/// whose children never end (a node that mints new children each time it is asked) would
/// otherwise never finish.
const MAX_TREE_ROWS: usize = 1 << 20;

/// The tree's expansion, its rows and its animations: one owner for all three.
struct Model<N> {
    source: Rc<dyn TreeNodeSource<Node = N>>,
    /// The nodes the application wants expanded, in the roster or not.
    #[expect(
        clippy::disallowed_types,
        reason = "a set keyed by the application's tree nodes"
    )]
    expanded: HashSet<N>,
    roster: Roster<N>,
    /// Oldest first, at most [`MAX_TREE_REVEALS`].
    reveals: Vec<Reveal<N>>,
    duration: Duration,
    vsync: Option<Vsync>,
    rebuild: RebuildHandle,
    /// What the model let go of while borrowed (rows, nodes, animations, a replaced roster),
    /// released once it is not: its `Drop` is code the tree does not own.
    retired: Vec<Box<dyn Any>>,
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> Model<N> {
    /// The rows of `nodes` at `depth` and of every expanded node below them, at most `room`.
    ///
    /// The walk is iterative and expands each node once: a node met again (one the source
    /// lists as its own descendant, or twice) is shown without its children, and the walk stops
    /// at `room` rows. Both refusals are logged.
    fn rows_of(&self, nodes: Vec<N>, depth: usize, room: usize) -> Vec<Row<N>> {
        let mut rows = Vec::new();
        #[expect(
            clippy::disallowed_types,
            reason = "a set keyed by the application's tree nodes"
        )]
        let mut expanded_here = HashSet::new();
        let mut levels = vec![(depth, nodes.into_iter().enumerate())];
        while let Some((depth, level)) = levels.last_mut() {
            let depth = *depth;
            let Some((position, node)) = level.next() else {
                levels.pop();
                continue;
            };
            if rows.len() >= room {
                tracing::error!(
                    limit = MAX_TREE_ROWS,
                    "a tree shows at most its limit of rows; the rows past it are left out"
                );
                break;
            }
            let has_children = self.source.has_children(&node);
            let children = if has_children && self.expanded.contains(&node) {
                if expanded_here.insert(node.clone()) {
                    self.source.children(&node)
                } else {
                    tracing::error!(
                        ?node,
                        "a tree node is listed again below itself or twice; it is shown without \
                         its children"
                    );
                    Vec::new()
                }
            } else {
                Vec::new()
            };
            rows.push(Row {
                node,
                depth,
                position,
                has_children,
            });
            if !children.is_empty() {
                levels.push((depth + 1, children.into_iter().enumerate()));
            }
        }
        rows
    }

    /// Expands or collapses `node` (see the module documentation).
    ///
    /// The rows a node shows imply it is expanded: an expansion marks the node before its rows
    /// arrive, and a collapse removes or hides the rows before it unmarks the node, so a panic
    /// between the two leaves an expanded node whose rows are missing, which the next toggle
    /// collapses, never a collapsed node whose rows show. No node or animation is dropped while
    /// the model changes: each is retired and released after.
    fn toggle(&mut self, node: &N) {
        let Some(at) = self.roster.index_of(node) else {
            // A node under a collapsed ancestor: only what it should be when shown changes.
            if self.source.has_children(node) {
                match self.expanded.take(node) {
                    Some(stored) => self.retire(stored),
                    None => {
                        self.expanded.insert(node.clone());
                    }
                }
            }
            return;
        };
        let row = &self.roster.rows()[at];
        if !row.has_children {
            return;
        }
        let depth = row.depth;
        let expand = !self.expanded.contains(node);
        if let Some(reveal) = self.reveals.iter().find(|reveal| reveal.node == *node) {
            let controller = reveal.driver.controller().clone();
            if expand {
                self.flip(node, true);
                let _run = controller.forward();
            } else {
                let _run = controller.reverse();
                self.flip(node, false);
            }
            self.rebuild.schedule(RebuildReason::AnimationTick);
            return;
        }
        // Children are asked before any state changes: the source is code the tree does not own.
        let inserted = if expand {
            let children = self.source.children(node);
            let room = MAX_TREE_ROWS.saturating_sub(self.roster.rows().len());
            self.rows_of(children, depth + 1, room)
        } else {
            Vec::new()
        };
        let animates = !self.duration.is_zero() && self.vsync.is_some();
        if expand {
            self.flip(node, true);
            let count = inserted.len();
            let gone = self.roster.splice(at + 1..at + 1, inserted);
            self.retire(gone);
            if animates && count > 0 {
                self.start(node, 0.0, true);
            }
        } else {
            if animates && !self.roster.block(at).is_empty() {
                self.start(node, 1.0, false);
            } else {
                self.remove_block(at);
            }
            self.flip(node, false);
        }
        while self.reveals.len() > MAX_TREE_REVEALS {
            let oldest = self.reveals.remove(0);
            self.finish(oldest);
        }
        self.rebuild.schedule(RebuildReason::AnimationTick);
    }

    /// Marks `node` expanded or not; a node unmarked is retired, not dropped.
    fn flip(&mut self, node: &N, expand: bool) {
        if expand {
            self.expanded.insert(node.clone());
        } else if let Some(stored) = self.expanded.take(node) {
            self.retire(stored);
        }
    }

    /// Starts the clock of `node`'s block at `from`, running forward or in reverse.
    fn start(&mut self, node: &N, from: f64, forward: bool) {
        let driver = AnimationController::builder(self.duration)
            .debug_label("TreeSliver.reveal")
            .build_on(self.vsync.as_ref());
        let controller = driver.controller();
        let _ = controller.set_value(from);
        let rebuild = self.rebuild.clone();
        let settles = controller.listen_status(Rc::new(move |status: AnimationStatus| {
            if !status.is_directional() {
                rebuild.schedule(RebuildReason::AnimationTick);
            }
        }));
        let _run = if forward {
            controller.forward()
        } else {
            controller.reverse()
        };
        let progress: Rc<dyn Animation<f64>> = Rc::new(controller.clone());
        self.reveals.push(Reveal {
            node: node.clone(),
            driver,
            progress,
            _settles: settles,
        });
    }

    /// Removes the rows of the block under row `at`, and the animations of the blocks inside it.
    fn remove_block(&mut self, at: usize) {
        let block = self.roster.block(at);
        if block.is_empty() {
            return;
        }
        let rows = self.roster.rows();
        let inside: Vec<usize> = self
            .reveals
            .iter()
            .enumerate()
            .filter(|(_, reveal)| {
                rows[block.clone()]
                    .iter()
                    .any(|row| row.node == reveal.node)
            })
            .map(|(index, _)| index)
            .collect();
        let gone = self.roster.splice(block, Vec::new());
        self.retire(gone);
        for index in inside.into_iter().rev() {
            let reveal = self.reveals.remove(index);
            self.retire(reveal);
        }
    }

    /// Ends a block's animation where its node's expansion says it ends: an expanded node keeps
    /// its rows, a collapsed one loses them.
    fn finish(&mut self, reveal: Reveal<N>) {
        if !self.expanded.contains(&reveal.node)
            && let Some(at) = self.roster.index_of(&reveal.node)
        {
            self.remove_block(at);
        }
        self.retire(reveal);
    }

    /// Whether `reveal` is done: its clock settled where its node's expansion says it ends, or
    /// its node left the roster.
    fn ends(&self, reveal: &Reveal<N>) -> bool {
        let settled = match reveal.driver.controller().status() {
            AnimationStatus::ForwardSettled => self.expanded.contains(&reveal.node),
            AnimationStatus::ReverseSettled => !self.expanded.contains(&reveal.node),
            _ => false,
        };
        settled || self.roster.index_of(&reveal.node).is_none()
    }

    /// Ends every animation whose clock settled, and drops those whose node left the roster.
    ///
    /// Finishing one can remove others (the animations of the blocks inside the rows it
    /// removes), so each step looks again from the oldest.
    fn settle(&mut self) {
        while let Some(index) = self.reveals.iter().position(|reveal| self.ends(reveal)) {
            let reveal = self.reveals.remove(index);
            self.finish(reveal);
        }
    }

    /// Moves every clock to `vsync`.
    fn rebind(&mut self, vsync: Option<Vsync>) {
        self.vsync = vsync;
        let vsync = self.vsync.clone();
        let reveals = &mut self.reveals;
        if let Err(error) = VsyncUpdate::run(|update| {
            for reveal in reveals.iter_mut() {
                update.rebind_controller(&mut reveal.driver, vsync.as_ref());
            }
        }) {
            tracing::error!(%error, "a tree sliver lost its frame registry");
        }
    }

    /// A new roster from the source's roots, with every animation dropped and the expansion
    /// kept.
    fn restart(&mut self, extent: TreeRowExtent<N>) {
        let rows = self.rows_of(self.source.roots(), 0, MAX_TREE_ROWS);
        let old = std::mem::replace(&mut self.roster, Roster::new(rows, extent));
        self.retire(old);
        let dropped = std::mem::take(&mut self.reveals);
        self.retire(dropped);
    }

    /// Keeps `value` until the model is not borrowed: its `Drop` is code the tree does not own.
    fn retire(&mut self, value: impl Any) {
        self.retired.push(Box::new(value));
    }

    /// Hands what the model retired to `outbox`, which releases it once the borrow ends.
    fn release_into(&mut self, outbox: &mut Outbox) {
        for retired in self.retired.drain(..) {
            outbox.release(retired);
        }
    }
}

/// Builds the view of one row.
type RowBuilder<N> = Rc<dyn Fn(&TreeRow<N>) -> BoxedView>;

/// A lazy list of a tree's visible rows (see the module documentation).
///
/// ```
/// use std::rc::Rc;
/// use flui_widgets::prelude::*;
/// use flui_widgets::{TreeNodeSource, TreeRowExtent, TreeSliver};
///
/// /// Folders 0 and 1, each holding two files.
/// struct Folders;
///
/// impl TreeNodeSource for Folders {
///     type Node = String;
///     fn roots(&self) -> Vec<String> {
///         vec!["0".into(), "1".into()]
///     }
///     fn children(&self, node: &String) -> Vec<String> {
///         vec![format!("{node}/a"), format!("{node}/b")]
///     }
///     fn has_children(&self, node: &String) -> bool {
///         !node.contains('/')
///     }
/// }
///
/// let tree = TreeSliver::new(Rc::new(Folders), TreeRowExtent::fixed(40.0), |row| {
///     Text::new(row.node.clone()).boxed()
/// });
/// let _ = CustomScrollView::new((tree,));
/// ```
#[derive(StatefulView)]
pub struct TreeSliver<S: TreeNodeSource> {
    source: Rc<S>,
    extent: TreeRowExtent<S::Node>,
    row_builder: RowBuilder<S::Node>,
    indentation: TreeIndentation,
    duration: Duration,
    controller: Option<TreeSliverController<S::Node>>,
}

impl<S: TreeNodeSource> Clone for TreeSliver<S> {
    fn clone(&self) -> Self {
        Self {
            source: Rc::clone(&self.source),
            extent: self.extent.clone(),
            row_builder: Rc::clone(&self.row_builder),
            indentation: self.indentation,
            duration: self.duration,
            controller: self.controller.clone(),
        }
    }
}

impl<S: TreeNodeSource> fmt::Debug for TreeSliver<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeSliver")
            .field("extent", &self.extent)
            .field("indentation", &self.indentation)
            .field("duration", &self.duration)
            .finish_non_exhaustive()
    }
}

impl<S: TreeNodeSource> TreeSliver<S> {
    /// The tree `source` reads, each row laid out at the extent `extent` gives it and built by
    /// `row_builder`. The source is shared, so the view that builds the tree hands the same one
    /// on across rebuilds: another source is another tree, and starts a new roster.
    #[must_use]
    pub fn new(
        source: Rc<S>,
        extent: TreeRowExtent<S::Node>,
        row_builder: impl Fn(&TreeRow<S::Node>) -> BoxedView + 'static,
    ) -> Self {
        Self {
            source,
            extent,
            row_builder: Rc::new(row_builder),
            indentation: TreeIndentation::STANDARD,
            duration: DEFAULT_TREE_TOGGLE_DURATION,
            controller: None,
        }
    }

    /// How far each level sets its rows in (default [`TreeIndentation::STANDARD`]).
    #[must_use]
    pub fn indentation(mut self, indentation: TreeIndentation) -> Self {
        self.indentation = indentation;
        self
    }

    /// How long a block takes to reveal or hide (default [`DEFAULT_TREE_TOGGLE_DURATION`]);
    /// zero changes the rows at once.
    #[must_use]
    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = duration;
        self
    }

    /// The controller that expands and collapses the tree's nodes. Another controller is
    /// another tree, and starts a new roster.
    #[must_use]
    pub fn controller(mut self, controller: TreeSliverController<S::Node>) -> Self {
        self.controller = Some(controller);
        self
    }
}

/// The state of a [`TreeSliver`]: its model and the controller attached to it.
pub struct TreeSliverState<N> {
    model: Rc<RefCell<Model<N>>>,
    controller: TreeSliverController<N>,
}

impl<N> fmt::Debug for TreeSliverState<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeSliverState").finish_non_exhaustive()
    }
}

impl<S: TreeNodeSource> StatefulView for TreeSliver<S> {
    type State = TreeSliverState<S::Node>;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let source: Rc<dyn TreeNodeSource<Node = S::Node>> = self.source.clone();
        #[expect(
            clippy::disallowed_types,
            reason = "a set keyed by the application's tree nodes"
        )]
        let mut expanded = HashSet::new();
        let mut pending: Vec<S::Node> = source.roots();
        // The nodes that start expanded, under roots and expanded nodes only: a node under a
        // collapsed one is asked when its parent expands. Each node is expanded once, and the
        // walk asks at most as many nodes as a tree shows rows.
        let mut asked = 0_usize;
        while let Some(node) = pending.pop() {
            asked += 1;
            if asked > MAX_TREE_ROWS {
                tracing::error!(
                    limit = MAX_TREE_ROWS,
                    "a tree's source names more nodes that start expanded than a tree shows \
                     rows; the rest start collapsed"
                );
                break;
            }
            if !expanded.contains(&node)
                && source.has_children(&node)
                && source.is_initially_expanded(&node)
            {
                pending.extend(source.children(&node));
                expanded.insert(node);
            }
        }
        let mut model = Model {
            source,
            expanded,
            roster: Roster::new(Vec::new(), self.extent.clone()),
            reveals: Vec::new(),
            duration: self.duration,
            vsync: None,
            rebuild: ctx.rebuild_handle(),
            retired: Vec::new(),
        };
        model.restart(self.extent.clone());
        let model = Rc::new(RefCell::new(model));
        let controller = TreeSliverController::attached(self.controller.clone(), &model);
        TreeSliverState { model, controller }
    }
}

impl<S: TreeNodeSource> ViewState<TreeSliver<S>> for TreeSliverState<S::Node> {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let vsync = VsyncScope::maybe_of(ctx);
        commit(&self.model, |model, outbox| {
            model.rebind(vsync);
            model.release_into(outbox);
        });
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let vsync = VsyncScope::maybe_of(ctx);
        commit(&self.model, |model, outbox| {
            model.rebind(vsync);
            model.release_into(outbox);
        });
    }

    fn did_update_view(&mut self, old: &TreeSliver<S>, new: &TreeSliver<S>) {
        let controller_changed = old.controller != new.controller;
        if controller_changed {
            self.controller.detach(&self.model);
            self.controller = TreeSliverController::attached(new.controller.clone(), &self.model);
        }
        commit(&self.model, |model, outbox| {
            model.duration = new.duration;
            if !Rc::ptr_eq(&old.source, &new.source) {
                model.source = new.source.clone();
            }
            if controller_changed
                || !Rc::ptr_eq(&old.source, &new.source)
                || !old.extent.same_as(&new.extent)
            {
                model.restart(new.extent.clone());
            }
            model.release_into(outbox);
        });
    }

    fn build(&self, view: &TreeSliver<S>, _ctx: &dyn BuildContext) -> impl IntoView {
        let (revision, reveals, expanded) = commit(&self.model, |model, outbox| {
            model.settle();
            let revision = model.roster.revision();
            let reveals: Rc<[TreeReveal]> = model
                .reveals
                .iter()
                .filter_map(|reveal| {
                    let at = model.roster.index_of(&reveal.node)?;
                    let block = model.roster.block(at);
                    (!block.is_empty()).then(|| TreeReveal::new(block, Rc::clone(&reveal.progress)))
                })
                .collect();
            let expanded = Rc::new(model.expanded.clone());
            model.release_into(outbox);
            (revision, reveals, expanded)
        });

        let rows = Rc::clone(&revision);
        let row_builder = Rc::clone(&view.row_builder);
        let controller = self.controller.clone();
        let builder: Rc<dyn Fn(usize) -> Option<BoxedView>> = Rc::new(move |index| {
            let row = rows.row(index)?;
            let tree_row = TreeRow {
                node: row.node.clone(),
                depth: row.depth,
                is_expanded: row.has_children && expanded.contains(&row.node),
                has_children: row.has_children,
                controller: controller.clone(),
            };
            let level = NonZeroU32::try_from(
                u32::try_from(row.depth.saturating_add(1)).unwrap_or(u32::MAX),
            )
            .unwrap_or(NonZeroU32::MAX);
            let mut semantics = Semantics::new()
                .container(true)
                .role(SemanticsRole::TreeItem)
                .level(level)
                .position_in_set(row.position);
            if row.has_children {
                semantics = semantics.expanded(tree_row.is_expanded);
            }
            Some(
                KeyedRow {
                    key: ValueKey::new(row.node.clone()),
                    child: semantics.child(row_builder(&tree_row)).boxed(),
                }
                .boxed(),
            )
        });
        let keys = Rc::clone(&revision);
        let find = move |key: &dyn ViewKey| {
            (key as &dyn std::any::Any)
                .downcast_ref::<ValueKey<S::Node>>()
                .and_then(|key| keys.index_of(key.value()))
        };
        // A row publishes its own place among its siblings; the list numbers none of them.
        let mapping =
            SemanticSetMapping::interleaved(Rc::new(|_| None), 0).composed_at(0, SetSize::Unknown);
        SliverTree::new(
            SliverTreeConfig::new(revision, view.indentation, reveals),
            builder,
        )
        .find_index_by_key(find)
        .semantics(mapping)
    }

    fn dispose(&mut self) {
        self.controller.detach(&self.model);
        // A driver's `Drop` disposes its clock: every animation is released once the model is
        // not borrowed.
        commit(&self.model, |model, outbox| {
            for reveal in std::mem::take(&mut model.reveals) {
                outbox.release(reveal);
            }
            model.release_into(outbox);
        });
    }
}

/// Carries a row's node into the sliver as its key, so the row keeps its element wherever its
/// node moves.
#[derive(Clone, StatelessView)]
struct KeyedRow<N: Clone + Eq + Hash + 'static> {
    #[view(key)]
    key: ValueKey<N>,
    child: BoxedView,
}

impl<N> StatelessView for KeyedRow<N>
where
    N: Clone + Eq + Hash + fmt::Debug + 'static,
{
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }
}
