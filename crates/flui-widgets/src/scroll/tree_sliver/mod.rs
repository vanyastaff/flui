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
/// A tree with no controller of its own makes one, which each row's [`TreeRow`] carries.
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

    fn with_model<R>(
        &self,
        command: impl FnOnce(&mut Model<N>) -> R,
    ) -> Result<R, TreeCommandError> {
        let model = self
            .model
            .borrow()
            .upgrade()
            .ok_or(TreeCommandError::Detached)?;
        let mut model = model.try_borrow_mut().map_err(|_| TreeCommandError::Busy)?;
        Ok(command(&mut model))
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

    fn attach(&self, model: &Rc<RefCell<Model<N>>>) {
        *self.model.borrow_mut() = Rc::downgrade(model);
    }

    fn detach(&self, model: &Rc<RefCell<Model<N>>>) {
        let mut held = self.model.borrow_mut();
        if std::ptr::eq(held.as_ptr(), Rc::as_ptr(model)) {
            *held = Weak::new();
        }
    }
}

/// A block that reveals or hides: its node, the clock that drives it, the clock as the render
/// object samples it, and the watch that rebuilds the tree when the clock settles.
struct Reveal<N> {
    node: N,
    driver: DrivenController,
    progress: Rc<dyn Animation<f64>>,
    _settles: Subscription,
}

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
    /// Animations dropped while the model was borrowed, released once it is not: a driver's
    /// `Drop` runs code the tree does not own.
    retired: Vec<Reveal<N>>,
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> Model<N> {
    /// The rows of `nodes` at `depth` and of every expanded node below them.
    fn rows_of(&self, nodes: Vec<N>, depth: usize, out: &mut Vec<Row<N>>) {
        for (position, node) in nodes.into_iter().enumerate() {
            let has_children = self.source.has_children(&node);
            let expanded = has_children && self.expanded.contains(&node);
            let children = if expanded {
                self.source.children(&node)
            } else {
                Vec::new()
            };
            out.push(Row {
                node,
                depth,
                position,
                has_children,
            });
            self.rows_of(children, depth + 1, out);
        }
    }

    /// Expands or collapses `node` (see the module documentation).
    fn toggle(&mut self, node: &N) {
        let Some(at) = self.roster.index_of(node) else {
            // A node under a collapsed ancestor: only what it should be when shown changes.
            if self.source.has_children(node) && !self.expanded.remove(node) {
                self.expanded.insert(node.clone());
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
            let controller = reveal.driver.controller();
            let _run = if expand {
                controller.forward()
            } else {
                controller.reverse()
            };
            self.flip(node, expand);
            self.rebuild.schedule(RebuildReason::AnimationTick);
            return;
        }
        // Children are asked before any state changes: the source is code the tree does not own.
        let inserted = if expand {
            let mut rows = Vec::new();
            let children = self.source.children(node);
            self.rows_of(children, depth + 1, &mut rows);
            rows
        } else {
            Vec::new()
        };
        let animates = !self.duration.is_zero() && self.vsync.is_some();
        if expand {
            self.flip(node, true);
            let count = inserted.len();
            self.roster.splice(at + 1..at + 1, inserted);
            if animates && count > 0 {
                self.start(node, 0.0, true);
            }
        } else {
            self.flip(node, false);
            if animates && !self.roster.block(at).is_empty() {
                self.start(node, 1.0, false);
            } else {
                self.remove_block(at);
            }
        }
        while self.reveals.len() > MAX_TREE_REVEALS {
            let oldest = self.reveals.remove(0);
            self.finish(oldest);
        }
        self.rebuild.schedule(RebuildReason::AnimationTick);
    }

    fn flip(&mut self, node: &N, expand: bool) {
        if expand {
            self.expanded.insert(node.clone());
        } else {
            self.expanded.remove(node);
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
        for index in inside.into_iter().rev() {
            let gone = self.reveals.remove(index);
            self.retired.push(gone);
        }
        self.roster.splice(block, Vec::new());
    }

    /// Ends a block's animation where its node's expansion says it ends: an expanded node keeps
    /// its rows, a collapsed one loses them.
    fn finish(&mut self, reveal: Reveal<N>) {
        if !self.expanded.contains(&reveal.node)
            && let Some(at) = self.roster.index_of(&reveal.node)
        {
            self.remove_block(at);
        }
        self.retired.push(reveal);
    }

    /// Ends every animation whose clock settled, and drops those whose node left the roster.
    fn settle(&mut self) {
        let mut index = 0;
        while index < self.reveals.len() {
            let reveal = &self.reveals[index];
            let status = reveal.driver.controller().status();
            let in_roster = self.roster.index_of(&reveal.node).is_some();
            let settled = match status {
                AnimationStatus::ForwardSettled => self.expanded.contains(&reveal.node),
                AnimationStatus::ReverseSettled => !self.expanded.contains(&reveal.node),
                _ => false,
            };
            if settled || !in_roster {
                let reveal = self.reveals.remove(index);
                self.finish(reveal);
            } else {
                index += 1;
            }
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
        let mut rows = Vec::new();
        self.rows_of(self.source.roots(), 0, &mut rows);
        self.roster = Roster::new(rows, extent);
        let dropped = std::mem::take(&mut self.reveals);
        self.retired.extend(dropped);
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
        // collapsed one is asked when its parent expands.
        while let Some(node) = pending.pop() {
            if source.has_children(&node) && source.is_initially_expanded(&node) {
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
        let controller = self.controller.clone().unwrap_or_default();
        controller.attach(&model);
        TreeSliverState { model, controller }
    }
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> TreeSliverState<N> {
    /// Releases the animations the model retired, once it is not borrowed.
    fn release_retired(&self) {
        let retired = std::mem::take(&mut self.model.borrow_mut().retired);
        drop(retired);
    }
}

impl<S: TreeNodeSource> ViewState<TreeSliver<S>> for TreeSliverState<S::Node> {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.model.borrow_mut().rebind(VsyncScope::maybe_of(ctx));
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.model.borrow_mut().rebind(VsyncScope::maybe_of(ctx));
        self.release_retired();
    }

    fn did_update_view(&mut self, old: &TreeSliver<S>, new: &TreeSliver<S>) {
        let controller_changed = old.controller != new.controller;
        if controller_changed {
            self.controller.detach(&self.model);
            self.controller = new.controller.clone().unwrap_or_default();
            self.controller.attach(&self.model);
        }
        {
            let mut model = self.model.borrow_mut();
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
        }
        self.release_retired();
    }

    fn build(&self, view: &TreeSliver<S>, _ctx: &dyn BuildContext) -> impl IntoView {
        let (revision, reveals, expanded) = {
            let mut model = self.model.borrow_mut();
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
            (revision, reveals, Rc::new(model.expanded.clone()))
        };
        self.release_retired();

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
        let reveals = {
            let mut model = self.model.borrow_mut();
            let mut reveals = std::mem::take(&mut model.reveals);
            reveals.append(&mut model.retired);
            reveals
        };
        for mut reveal in reveals {
            reveal.driver.dispose();
        }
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
