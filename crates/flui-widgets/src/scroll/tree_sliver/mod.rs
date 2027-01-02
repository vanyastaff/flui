//! [`TreeSliver`]: a lazy list of a tree's visible rows, each set in by its depth, whose nodes
//! expand and collapse with their rows sliding in and out as one block.
//!
//! One owner holds the tree's expansion: what was decided for each node (a node starts as its
//! source says when it first gets a row), the roster of visible rows, and the animation of each
//! block that is revealing or hiding. A
//! toggle edits the roster at once (an expansion inserts the node's visible descendants, asking
//! the source for its children then and not before) and starts the block's animation; a
//! collapse keeps the block's rows until its animation ends, and the build that follows removes
//! them. A second toggle of a node while its block animates turns the animation back from where
//! it is. When a block's rows leave the roster, every animation of a block inside them is
//! dropped with them, so no hidden row keeps a running clock. Without a duration or without a
//! `AnimationRegistry` a toggle changes the rows at once, and so it does under the platform's
//! reduced-motion policy, which settles a block's clock at its first sample.
//!
//! Each row carries its node's key, so its element and state follow the node when rows are
//! inserted or removed above it, and publishes the semantics of a tree item: its level, its
//! position among its siblings, when it has children whether it is expanded, and, under a
//! [`selected`](TreeSliver::selected) rule, whether it is selected. A row of a
//! block that is revealing or hiding takes no focus until the block settles: the reveal may
//! hide it whole, and a row nobody sees is no place for the focus.

mod expansion;
mod retired;
mod roster;

use std::any::Any;
use std::cell::RefCell;
#[expect(
    clippy::disallowed_types,
    reason = "a set keyed by the application's tree nodes"
)]
use std::collections::HashSet;
use std::fmt;
use std::hash::{BuildHasher, Hash, RandomState};
use std::num::NonZeroU32;
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Duration;

use flui_animation::{
    Animation, AnimationController, AnimationRegistry, AnimationRegistryUpdate, AnimationStatus,
    DrivenController,
};
use flui_foundation::CreationSite;
use flui_foundation::geometry::Axis;
use flui_foundation::panic::commit;
use flui_foundation::{Subscription, TextDirection, ValueKey, ViewKey};
use flui_interaction::focus::KeyEventResult;
use flui_objects::{MAX_TREE_REVEALS, TreeIndentation, TreeReveal, TreeRowDelegate};
use flui_platform::input::keyboard::{ImeComposition, Key, KeyState, NamedKey};
use flui_semantics::{SemanticsRole, SetSize};
use flui_view::element::{SliverTree, SliverTreeConfig};
use flui_view::environment::AnimationRegistryScope;
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView, StatelessView};
use flui_view::{BoxedView, IntoView, RebuildHandle, RebuildReason, ViewExt, ViewState};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use self::expansion::Expansion;
use self::retired::{RetiredModelValues, RetiringValue};
pub use self::roster::TreeRowExtent;
use self::roster::{Roster, Row};
use crate::Directionality;
use crate::command_modifiers::command_modifiers;
use crate::interaction::{ExcludeFocus, Focus};
use crate::scroll::list_focus::{FocusableList, ListFocusConfig, ListItemFocus};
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

    /// Whether `node` starts expanded. Asked of a node with children when it gets a row and
    /// the tree keeps no expansion for it: at mount, and under a node that expands later. Once
    /// the node was expanded, by this answer or by the controller, the tree keeps what the
    /// controller decides for it, so a node the application collapsed does not reopen.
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
    /// runs while it holds its state (a node source, a node's `Eq`, `Hash` or `Clone`).
    #[error("the tree is changing its rows; the command arrived from code it runs")]
    Busy,
}

/// Expands and collapses the nodes of the [`TreeSliver`] that holds it.
///
/// A tree with no controller of its own makes one, which each row's [`TreeRow`] carries. A
/// controller drives one tree at a time, the first live one given it. A second tree given it
/// while the first lives waits for it: its rows carry a controller of its own, and this one
/// drives it from the moment the first tree lets go, when its element is disposed or it is
/// given another controller. So a tree that replaces another in one build takes the
/// controller over, whichever of the two the framework reaches first.
pub struct TreeSliverController<N> {
    holding: Rc<RefCell<Holding<N>>>,
}

/// Which tree a controller drives, and the trees that wait for it.
struct Holding<N> {
    /// The tree the controller drives.
    holder: Weak<RefCell<Model<N>>>,
    /// The other trees given the controller, oldest first. A tree leaves the list when it lets
    /// go of the controller, so the list is never longer than the live trees given it.
    waiting: Vec<Weak<RefCell<Model<N>>>>,
}

impl<N> Holding<N> {
    /// The model of the tree the controller drives. When that tree is gone, the oldest tree
    /// still waiting takes its place.
    fn current(&mut self) -> Option<Rc<RefCell<Model<N>>>> {
        if let Some(model) = self.holder.upgrade() {
            return Some(model);
        }
        self.waiting.retain(|waiting| waiting.strong_count() > 0);
        self.holder = if self.waiting.is_empty() {
            Weak::new()
        } else {
            self.waiting.remove(0)
        };
        self.holder.upgrade()
    }
}

impl<N> Clone for TreeSliverController<N> {
    fn clone(&self) -> Self {
        Self {
            holding: Rc::clone(&self.holding),
        }
    }
}

impl<N> fmt::Debug for TreeSliverController<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let holding = self.holding.borrow();
        let attached = holding.holder.strong_count() > 0
            || holding
                .waiting
                .iter()
                .any(|waiting| waiting.strong_count() > 0);
        f.debug_struct("TreeSliverController")
            .field("attached", &attached)
            .finish()
    }
}

impl<N> PartialEq for TreeSliverController<N> {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.holding, &other.holding)
    }
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> Default for TreeSliverController<N> {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> TreeSliverController<N> {
    /// A controller no tree holds yet.
    #[must_use]
    pub fn new() -> Self {
        Self {
            holding: Rc::new(RefCell::new(Holding {
                holder: Weak::new(),
                waiting: Vec::new(),
            })),
        }
    }

    /// Runs `command` on the model of the tree that holds this controller, as [`commit_model`]
    /// does.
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
            .holding
            .borrow_mut()
            .current()
            .ok_or(TreeCommandError::Detached)?;
        if model.try_borrow_mut().is_err() {
            return Err(TreeCommandError::Busy);
        }
        Ok(commit_model(&model, command))
    }

    /// Expands `node` when it is collapsed and collapses it when it is expanded. A node with no
    /// children is left as it is.
    ///
    /// # Errors
    ///
    /// [`TreeCommandError`] when no tree holds the controller or the tree is busy.
    pub fn toggle(&self, node: &N) -> Result<(), TreeCommandError> {
        self.with_model(|model| model.set(node, !model.is_expanded(node)))
    }

    /// Expands `node`, when it has children and is collapsed.
    ///
    /// # Errors
    ///
    /// [`TreeCommandError`] when no tree holds the controller or the tree is busy.
    pub fn expand(&self, node: &N) -> Result<(), TreeCommandError> {
        self.with_model(|model| model.set(node, true))
    }

    /// Collapses `node`, when it is expanded.
    ///
    /// # Errors
    ///
    /// [`TreeCommandError`] when no tree holds the controller or the tree is busy.
    pub fn collapse(&self, node: &N) -> Result<(), TreeCommandError> {
        self.with_model(|model| model.set(node, false))
    }

    /// Whether `node` is expanded, or expanding. A node that has had no row yet and that no
    /// command expanded or collapsed answers as its source says it starts.
    ///
    /// # Errors
    ///
    /// [`TreeCommandError`] when no tree holds the controller or the tree is busy.
    pub fn is_expanded(&self, node: &N) -> Result<bool, TreeCommandError> {
        self.with_model(|model| model.is_expanded(node))
    }

    /// Attaches this controller to the tree whose model is `model`, or, while another live tree
    /// holds it, puts the tree among those that wait for it.
    fn attach(&self, model: &Rc<RefCell<Model<N>>>) -> Attachment {
        // Declared before the borrow below, so the holder's model is let go of after it.
        let current = self.holding.borrow_mut().current();
        let held_by_another = current
            .as_ref()
            .is_some_and(|other| !Rc::ptr_eq(other, model));
        let mut holding = self.holding.borrow_mut();
        if held_by_another {
            let this = Rc::as_ptr(model);
            if !holding
                .waiting
                .iter()
                .any(|waiting| std::ptr::eq(waiting.as_ptr(), this))
            {
                holding.waiting.push(Rc::downgrade(model));
            }
            return Attachment::Waiting;
        }
        holding.holder = Rc::downgrade(model);
        Attachment::Attached
    }

    /// The controllers of the tree whose model is `model`, given `controller` by its view: the
    /// one its rows carry, and the application's while the tree waits for it.
    ///
    /// The rows carry the application's controller when the tree holds it, and one of the
    /// tree's own when there is none or another live tree holds it.
    fn attached(controller: Option<Self>, model: &Rc<RefCell<Model<N>>>) -> (Self, Option<Self>) {
        let awaited = match controller {
            Some(controller) => match controller.attach(model) {
                Attachment::Attached => return (controller, None),
                Attachment::Waiting => {
                    tracing::debug!(
                        "a TreeSliverController drives one tree at a time; a tree given it \
                         while another holds it waits for that tree to let go"
                    );
                    Some(controller)
                }
            },
            None => None,
        };
        let own = Self::new();
        let _fresh = own.attach(model);
        (own, awaited)
    }

    /// Lets go of the tree whose model is `model`: it no longer waits for this controller, and
    /// when it held it, the oldest tree that waits takes it at the next command or attachment.
    fn detach(&self, model: &Rc<RefCell<Model<N>>>) {
        let mut holding = self.holding.borrow_mut();
        let this = Rc::as_ptr(model);
        holding
            .waiting
            .retain(|waiting| !std::ptr::eq(waiting.as_ptr(), this));
        if std::ptr::eq(holding.holder.as_ptr(), this) {
            holding.holder = Weak::new();
        }
    }
}

/// What attaching a controller to a tree did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
enum Attachment {
    /// The tree holds the controller.
    Attached,
    /// Another live tree holds the controller, and this one waits for it.
    Waiting,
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

/// How many times a build that fails to end the blocks whose clocks settled asks for the build
/// that ends them again. A settled clock asks for one build, so a panic of the application's
/// code in that build would leave the blocks until something else rebuilt the tree; the bound
/// stops a panic that persists from asking for frames without end.
const SETTLE_RETRIES: u8 = 3;

/// The tree's expansion, its rows and its animations: one owner for all three.
struct Model<N> {
    source: Rc<dyn TreeNodeSource<Node = N>>,
    /// What was decided for each node, in the roster or not.
    expansion: Expansion<N>,
    roster: Roster<N>,
    /// Oldest first, at most [`MAX_TREE_REVEALS`].
    reveals: Vec<Reveal<N>>,
    duration: Duration,
    animation_registry: Option<AnimationRegistry>,
    rebuild: RebuildHandle,
    /// The builds a [`settle`](Self::settle) that fails may still ask for, restored when one
    /// completes.
    settle_retries: u8,
    /// What the model let go of while borrowed (rows, nodes, animations, a replaced roster),
    /// released once it is not: its `Drop` is code the tree does not own.
    retired_model_values: RetiredModelValues,
}

/// What a walk of the source produced.
struct Walk<N: 'static> {
    rows: RetiringValue<Vec<Row<N>>>,
    /// The rows of the nodes that start expanded and nothing was decided for, in walk order.
    starting: Vec<usize>,
}

/// The rows the removal of a block takes, and the places in `reveals` of the animations of the
/// blocks inside them, in order.
struct Removal {
    block: Range<usize>,
    inside: Vec<usize>,
}

/// Asks for a build when a panic unwinds past it, unless it was disarmed.
struct RebuildOnUnwind(Option<RebuildHandle>);

impl Drop for RebuildOnUnwind {
    fn drop(&mut self) {
        if let Some(rebuild) = self.0.take() {
            rebuild.schedule(RebuildReason::AnimationTick);
        }
    }
}

/// Runs `change` on `model`, and releases what the model retired once its borrow ends, whether
/// `change` returns or panics: a node's or an animation's `Drop` is code the tree does not own
/// (ADR-0287).
///
/// # Panics
///
/// Resumes the first panic of `change` or of a released value, once every retired value is
/// released.
fn commit_model<N: 'static, R>(
    model: &RefCell<Model<N>>,
    change: impl FnOnce(&mut Model<N>) -> R,
) -> R {
    commit(model, |model, outbox| {
        model.retired_model_values.release_into(outbox);
        change(model)
    })
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> Model<N> {
    /// Whether `node` is expanded: what was decided for it, and for a node with no row that
    /// nothing was decided for, how its source says it starts.
    fn is_expanded(&self, node: &N) -> bool {
        self.expansion.decided(node).unwrap_or_else(|| {
            self.roster.index_of(node).is_none()
                && self.source.has_children(node)
                && self.source.is_initially_expanded(node)
        })
    }

    /// The nodes of the roster whose children it shows: every expanded row with children.
    #[expect(
        clippy::disallowed_types,
        reason = "a set keyed by the application's tree nodes"
    )]
    fn shown_expanded(&self) -> HashSet<&N> {
        self.roster
            .rows()
            .iter()
            .filter(|row| row.has_children && row.is_expanded)
            .map(|row| &row.node)
            .collect::<HashSet<&N>>()
    }

    /// The rows of `nodes` at `depth` and of every expanded node below them, at most `room`.
    ///
    /// `under` is the node whose children `nodes` are, when the rows join the roster below it,
    /// and `None` for a walk from the roots that replaces the roster.
    ///
    /// A node with children that nothing was decided for is asked how it starts, and one that
    /// starts expanded is walked as expanded and named in the walk's `starting`.
    ///
    /// The walk is iterative and shows each node's children once: a node met again (one the
    /// source lists as its own descendant, or twice), `under` itself and a node whose children
    /// the roster already shows are shown without their children, and the walk stops at `room`
    /// rows. Both refusals are logged.
    ///
    /// The walk owns no node outside what the model holds for it: a source or a node that
    /// panics leaves every node walked so far to be released after the model's borrow.
    fn rows_of(&self, nodes: Vec<N>, depth: usize, room: usize, under: Option<&N>) -> Walk<N> {
        let root_count = nodes.len();
        let mut levels = self.retired_model_values.hold(vec![(
            depth,
            root_count,
            nodes.into_iter().enumerate(),
        )]);
        let mut rows = self.retired_model_values.hold(Vec::<Row<N>>::new());
        let mut starting = Vec::new();
        // The rows of the expanded nodes whose children this walk showed, by their nodes' hash.
        let hasher = RandomState::new();
        let mut shown_here: FxHashMap<u64, SmallVec<[usize; 1]>> = FxHashMap::default();
        // Built when the walk first meets an expanded node, and only for a walk under a node.
        let mut shown = None;
        while let Some((depth, sibling_count, level)) = levels.last_mut() {
            let depth = *depth;
            let sibling_count = *sibling_count;
            let Some((position, node)) = level.next() else {
                levels.pop();
                continue;
            };
            if rows.len() >= room {
                self.retired_model_values.keep(node);
                tracing::error!(
                    limit = MAX_TREE_ROWS,
                    "a tree shows at most its limit of rows; the rows past it are left out"
                );
                break;
            }
            let at = rows.len();
            rows.push(Row {
                node,
                depth,
                position,
                sibling_count,
                has_children: false,
                is_expanded: false,
            });
            let node = &rows[at].node;
            let has_children = self.source.has_children(node);
            let decided = if has_children {
                self.expansion.decided(node)
            } else {
                Some(false)
            };
            let expanded = decided.unwrap_or_else(|| self.source.is_initially_expanded(node));
            let mut row_expanded = decided == Some(true);
            let children = if expanded {
                let hash = hasher.hash_one(node);
                let listed_again = under.is_some_and(|under| {
                    *under == *node
                        || shown
                            .get_or_insert_with(|| self.shown_expanded())
                            .contains(node)
                }) || shown_here
                    .get(&hash)
                    .is_some_and(|met| met.iter().any(|&row| rows[row].node == *node));
                if listed_again {
                    tracing::error!(
                        ?node,
                        "a tree node is listed again below itself or twice; it is shown without \
                         its children"
                    );
                    Vec::new()
                } else {
                    row_expanded = true;
                    shown_here.entry(hash).or_default().push(at);
                    if decided.is_none() {
                        starting.push(at);
                    }
                    self.source.children(node)
                }
            } else {
                Vec::new()
            };
            rows[at].has_children = has_children;
            rows[at].is_expanded = has_children && row_expanded;
            if !children.is_empty() {
                let child_count = children.len();
                levels.push((depth + 1, child_count, children.into_iter().enumerate()));
            }
        }
        Walk { rows, starting }
    }

    /// Decides expanded each node `walk` found that starts expanded.
    fn start_expanded(&mut self, walk: &Walk<N>) {
        for &row in &walk.starting {
            self.expansion
                .decide(&walk.rows[row].node, true, true, &self.retired_model_values);
        }
    }

    /// Expands or collapses `node` (see the module documentation); nothing changes for a node
    /// that is already so.
    ///
    /// Everything that runs the application's code (the source, a node's `Eq`, `Hash` and
    /// `Clone`) runs before the first change of the node, its rows and its clock, so a panic
    /// there leaves all three as they were. An animation the tree has no room for is ended
    /// first, before the toggle changes anything. No node or animation is dropped while the
    /// model changes: each is retired and released after.
    fn set(&mut self, node: &N, expand: bool) {
        if self.is_expanded(node) == expand {
            return;
        }
        let animates = !self.duration.is_zero() && self.animation_registry.is_some();
        // A toggle that may start an animation ends the oldest while the tree holds its limit,
        // so the tree never holds more than its render object animates.
        if animates
            && self.reveals.len() >= MAX_TREE_REVEALS
            && !self.reveals.iter().any(|reveal| reveal.node == *node)
            && self
                .roster
                .index_of(node)
                .is_some_and(|at| self.roster.rows()[at].has_children)
        {
            while self.reveals.len() >= MAX_TREE_REVEALS {
                self.finish(0);
            }
        }
        let Some(at) = self.roster.index_of(node) else {
            // A node under a collapsed ancestor: only what it should be when shown changes.
            if self.source.has_children(node) {
                let starts_expanded = !expand && self.source.is_initially_expanded(node);
                self.expansion
                    .decide(node, expand, starts_expanded, &self.retired_model_values);
            }
            return;
        };
        let row = &self.roster.rows()[at];
        if !row.has_children {
            return;
        }
        let depth = row.depth;
        let starts_expanded = !expand && self.source.is_initially_expanded(node);
        if let Some(reveal) = self.reveals.iter().find(|reveal| reveal.node == *node) {
            let controller = reveal.driver.controller().clone();
            self.roster
                .set_expanded(node, expand, &self.retired_model_values);
            // Decided before the clock turns: a clock that turned under a node still decided
            // the other way settles where nothing ends its block.
            self.expansion
                .decide(node, expand, starts_expanded, &self.retired_model_values);
            let _run = if expand {
                controller.forward()
            } else {
                controller.reverse()
            };
            self.rebuild.schedule(RebuildReason::AnimationTick);
            return;
        }
        if expand {
            let children = self.source.children(node);
            let room = MAX_TREE_ROWS.saturating_sub(self.roster.rows().len());
            let walk = self.rows_of(children, depth + 1, room, Some(node));
            let revealed = (animates && !walk.rows.is_empty())
                .then(|| self.retired_model_values.hold(node.clone()));
            self.roster
                .set_expanded(node, true, &self.retired_model_values);
            self.roster.unshare(&self.retired_model_values);
            self.start_expanded(&walk);
            self.expansion
                .decide(node, true, false, &self.retired_model_values);
            let gone =
                self.roster
                    .splice(at + 1..at + 1, walk.rows.take(), &self.retired_model_values);
            self.retire(gone);
            if let Some(revealed) = revealed {
                self.start(revealed.take(), 0.0, true);
            }
        } else if animates && !self.roster.block(at).is_empty() {
            let hidden = self.retired_model_values.hold(node.clone());
            self.roster
                .set_expanded(node, false, &self.retired_model_values);
            self.expansion
                .decide(node, false, starts_expanded, &self.retired_model_values);
            self.start(hidden.take(), 1.0, false);
        } else {
            let removal = self.removal_of(at);
            self.roster
                .set_expanded(node, false, &self.retired_model_values);
            self.expansion
                .decide(node, false, starts_expanded, &self.retired_model_values);
            let _animations_inside = self.remove(removal);
        }
        self.rebuild.schedule(RebuildReason::AnimationTick);
    }

    /// Starts the clock of `node`'s block at `from`, running forward or in reverse. Runs none
    /// of the application's code.
    fn start(&mut self, node: N, from: f64, forward: bool) {
        let driver = AnimationController::builder(self.duration)
            .debug_label("TreeSliver.reveal")
            .build_on(self.animation_registry.as_ref());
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
            node,
            driver,
            progress,
            _settles: settles,
        });
    }

    /// What removing the block under row `at` takes, with everything that runs the
    /// application's code done: a node's `Eq`, and its `Clone` where a revision still holds the
    /// rows. [`remove`](Self::remove) then runs none.
    fn removal_of(&mut self, at: usize) -> Removal {
        let block = self.roster.block(at);
        if block.is_empty() {
            return Removal {
                block,
                inside: Vec::new(),
            };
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
        self.roster.unshare(&self.retired_model_values);
        Removal { block, inside }
    }

    /// Removes the rows of `removal` and the animations of the blocks inside them, whose places
    /// in `reveals` it returns, in order.
    fn remove(&mut self, removal: Removal) -> Vec<usize> {
        let gone = self
            .roster
            .splice(removal.block, Vec::new(), &self.retired_model_values);
        self.retire(gone);
        for &index in removal.inside.iter().rev() {
            let reveal = self.reveals.remove(index);
            self.retire(reveal);
        }
        removal.inside
    }

    /// Ends the animation at `index` of `reveals` where its node's expansion says it ends: an
    /// expanded node keeps its rows, a collapsed one loses them.
    ///
    /// The animation stays in `reveals` until the rows are gone. Finding them and copying the
    /// rows a revision still holds runs the node's `Eq`, `Hash` and `Clone`, and a panic there
    /// leaves the block with the animation that ends it, for the next build to end again.
    fn finish(&mut self, index: usize) {
        let node = &self.reveals[index].node;
        let collapsed_at = if self.expansion.is_expanded(node) {
            None
        } else {
            self.roster.index_of(node)
        };
        let inside = match collapsed_at {
            Some(at) => {
                let removal = self.removal_of(at);
                self.remove(removal)
            }
            None => Vec::new(),
        };
        // A source that lists the node below itself puts its animation among those removed.
        if inside.contains(&index) {
            return;
        }
        let before = inside.iter().filter(|&&removed| removed < index).count();
        let reveal = self.reveals.remove(index - before);
        self.retire(reveal);
    }

    /// Whether `reveal` is done: its clock settled where its node's expansion says it ends, or
    /// its node left the roster.
    fn ends(&self, reveal: &Reveal<N>) -> bool {
        let settled = match reveal.driver.controller().status() {
            AnimationStatus::ForwardSettled => self.expansion.is_expanded(&reveal.node),
            AnimationStatus::ReverseSettled => !self.expansion.is_expanded(&reveal.node),
            _ => false,
        };
        settled || self.roster.index_of(&reveal.node).is_none()
    }

    /// Ends every animation whose clock settled, and drops those whose node left the roster.
    ///
    /// Finishing one can remove others (the animations of the blocks inside the rows it
    /// removes), so each step looks again from the oldest.
    ///
    /// A settled clock asks for one build, and ending a block runs the application's code. When
    /// that panics, the build that ends the blocks again is asked for here, at most
    /// [`SETTLE_RETRIES`] times until a settlement completes.
    fn settle(&mut self) {
        let mut retry = RebuildOnUnwind((self.settle_retries > 0).then(|| self.rebuild.clone()));
        self.settle_retries = self.settle_retries.saturating_sub(1);
        while let Some(index) = self.reveals.iter().position(|reveal| self.ends(reveal)) {
            self.finish(index);
        }
        self.settle_retries = SETTLE_RETRIES;
        retry.0 = None;
    }

    /// Moves every clock to `animation_registry`.
    fn rebind(&mut self, animation_registry: Option<AnimationRegistry>) {
        self.animation_registry = animation_registry;
        let animation_registry = self.animation_registry.clone();
        let reveals = &mut self.reveals;
        if let Err(error) = AnimationRegistryUpdate::run(|update| {
            for reveal in reveals.iter_mut() {
                update.rebind_controller(&mut reveal.driver, animation_registry.as_ref());
            }
        }) {
            tracing::error!(%error, "a tree sliver lost its frame registry");
        }
    }

    /// A new roster from the source's roots, with every animation dropped and the expansion
    /// kept. The source is walked before anything changes.
    fn restart(&mut self, extent: TreeRowExtent<N>) {
        let walk = self.rows_of(self.source.roots(), 0, MAX_TREE_ROWS, None);
        self.start_expanded(&walk);
        let old = std::mem::replace(&mut self.roster, Roster::new(walk.rows.take(), extent));
        self.retire(old);
        let dropped = std::mem::take(&mut self.reveals);
        self.retire(dropped);
    }

    /// Keeps `value` until the model is not borrowed: its `Drop` is code the tree does not own.
    fn retire(&mut self, value: impl Any) {
        self.retired_model_values.keep(value);
    }
}

/// Builds the view of one row.
type RowBuilder<N> = Rc<dyn Fn(&TreeRow<N>) -> BoxedView>;

/// Whether a node's row is a selected one.
type SelectedRule<N> = Rc<dyn Fn(&N) -> bool>;

/// The name a node's tree item is announced by.
type RowLabel<N> = Rc<dyn Fn(&N) -> String>;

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
///         vec!["0".to_owned(), "1".to_owned()]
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
    selected: Option<SelectedRule<S::Node>>,
    row_label: Option<RowLabel<S::Node>>,
    indentation: TreeIndentation,
    duration: Duration,
    controller: Option<TreeSliverController<S::Node>>,
    focusable: bool,
    empty_label: Option<Arc<str>>,
    #[view(site)]
    site: CreationSite,
}

impl<S: TreeNodeSource> Clone for TreeSliver<S> {
    fn clone(&self) -> Self {
        Self {
            source: Rc::clone(&self.source),
            extent: self.extent.clone(),
            row_builder: Rc::clone(&self.row_builder),
            selected: self.selected.clone(),
            row_label: self.row_label.clone(),
            indentation: self.indentation,
            duration: self.duration,
            controller: self.controller.clone(),
            focusable: self.focusable,
            empty_label: self.empty_label.clone(),
            site: self.site,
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
    /// on across rebuilds: another source is another tree, and starts a new roster. A new roster
    /// drops the animations of the old one and keeps the row at the top of the viewport there,
    /// when it still holds that row's node.
    #[must_use]
    #[track_caller]
    pub fn new(
        source: Rc<S>,
        extent: TreeRowExtent<S::Node>,
        row_builder: impl Fn(&TreeRow<S::Node>) -> BoxedView + 'static,
    ) -> Self {
        Self {
            source,
            extent,
            row_builder: Rc::new(row_builder),
            selected: None,
            row_label: None,
            indentation: TreeIndentation::STANDARD,
            duration: DEFAULT_TREE_TOGGLE_DURATION,
            controller: None,
            focusable: false,
            empty_label: None,
            site: CreationSite::here(),
        }
    }

    pub(crate) fn with_focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    pub(crate) fn with_empty_label(mut self, label: Option<Arc<str>>) -> Self {
        self.empty_label = label;
        self
    }

    /// Which rows are selected: the row of each node `is_selected` answers `true` for is
    /// announced as the selected tree item, and every other row as one that is not. Asked of a
    /// row each time it is built. A tree with no rule announces no selection, so a selection
    /// shown by colour alone is not one a screen reader hears.
    ///
    /// A row that can be selected is one a reader can pick, so its tree item needs a name: a
    /// row whose content is text gives it that text, but a row whose content is a control of
    /// its own, such as a button, keeps its name on the control. Name such rows with
    /// [`row_label`](Self::row_label).
    #[must_use]
    pub fn selected(mut self, is_selected: impl Fn(&S::Node) -> bool + 'static) -> Self {
        self.selected = Some(Rc::new(is_selected));
        self
    }

    /// The name each row's tree item is announced by: `label_of` answers for the row's node,
    /// asked each time the row is built. Without it a tree item takes its name from the text
    /// in its row, which a control in the row, such as a button, keeps for itself.
    #[must_use]
    pub fn row_label(mut self, label_of: impl Fn(&S::Node) -> String + 'static) -> Self {
        self.row_label = Some(Rc::new(label_of));
        self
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

/// The state of a [`TreeSliver`]: its model and the controllers attached to it.
pub struct TreeSliverState<N> {
    model: Rc<RefCell<Model<N>>>,
    /// The controller the tree's rows carry: the application's when the tree holds it, else
    /// one of the tree's own.
    controller: TreeSliverController<N>,
    /// The application's controller while another tree holds it and this one waits for it.
    awaited: Option<TreeSliverController<N>>,
}

impl<N: Clone + Eq + Hash + fmt::Debug + 'static> TreeSliverState<N> {
    /// Lets go of the controller the rows carry and of the one the tree waits for.
    fn let_go_of_controllers(&mut self) {
        self.controller.detach(&self.model);
        if let Some(awaited) = self.awaited.take() {
            awaited.detach(&self.model);
        }
    }
}

impl<N> fmt::Debug for TreeSliverState<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeSliverState").finish_non_exhaustive()
    }
}

impl<S: TreeNodeSource> StatefulView for TreeSliver<S> {
    type State = TreeSliverState<S::Node>;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // The source is first walked by the roster's first walk, which asks each node with
        // children it reaches how it starts: a node under a collapsed one is asked when the
        // walk that shows it reaches it.
        let mut model = Model {
            source: self.source.clone(),
            expansion: Expansion::new(),
            roster: Roster::new(Vec::new(), self.extent.clone()),
            reveals: Vec::new(),
            duration: self.duration,
            animation_registry: None,
            rebuild: ctx.rebuild_handle(),
            settle_retries: SETTLE_RETRIES,
            retired_model_values: RetiredModelValues::default(),
        };
        model.restart(self.extent.clone());
        let model = Rc::new(RefCell::new(model));
        let (controller, awaited) = TreeSliverController::attached(self.controller.clone(), &model);
        TreeSliverState {
            model,
            controller,
            awaited,
        }
    }
}

impl<S: TreeNodeSource> ViewState<TreeSliver<S>> for TreeSliverState<S::Node> {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let animation_registry = AnimationRegistryScope::maybe_of(ctx);
        commit_model(&self.model, |model| {
            model.rebind(animation_registry);
        });
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let animation_registry = AnimationRegistryScope::maybe_of(ctx);
        commit_model(&self.model, |model| {
            model.rebind(animation_registry);
        });
    }

    fn did_update_view(&mut self, old: &TreeSliver<S>, new: &TreeSliver<S>) {
        let controller_changed = old.controller != new.controller;
        if controller_changed {
            self.let_go_of_controllers();
            (self.controller, self.awaited) =
                TreeSliverController::attached(new.controller.clone(), &self.model);
        }
        commit_model(&self.model, |model| {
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
        });
    }

    fn build(&self, view: &TreeSliver<S>, ctx: &dyn BuildContext) -> impl IntoView {
        let (revision, reveals, animating) = commit_model(&self.model, |model| {
            model.settle();
            let revision = model.roster.revision();
            let blocks: Vec<(Range<usize>, Rc<dyn Animation<f64>>)> = model
                .reveals
                .iter()
                .filter_map(|reveal| {
                    let at = model.roster.index_of(&reveal.node)?;
                    let block = model.roster.block(at);
                    (!block.is_empty()).then(|| (block, Rc::clone(&reveal.progress)))
                })
                .collect();
            let animating: Rc<[Range<usize>]> =
                blocks.iter().map(|(block, _)| block.clone()).collect();
            let reveals: Rc<[TreeReveal]> = blocks
                .into_iter()
                .map(|(block, progress)| TreeReveal::new(block, progress))
                .collect();
            (revision, reveals, animating)
        });

        let item_count = revision.len();
        let focusable = view.focusable;
        let direction = if focusable {
            Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr)
        } else {
            TextDirection::Ltr
        };
        let rows = Rc::clone(&revision);
        let row_builder = Rc::clone(&view.row_builder);
        let selected = view.selected.clone();
        let row_label = view.row_label.clone();
        let controller = self.controller.clone();
        let builder: Rc<dyn Fn(usize) -> Option<BoxedView>> = Rc::new(move |index| {
            let row = rows.row(index)?;
            let tree_row = TreeRow {
                node: row.node.clone(),
                depth: row.depth,
                is_expanded: row.has_children && row.is_expanded,
                has_children: row.has_children,
                controller: controller.clone(),
            };
            let level = NonZeroU32::try_from(
                u32::try_from(row.depth.saturating_add(1)).unwrap_or(u32::MAX),
            )
            .unwrap_or(NonZeroU32::MAX);
            // The reveal may hide the row whole, and only the layout knows which rows it hides.
            let hidden_by_a_reveal = animating.iter().any(|block| block.contains(&index));
            let mut semantics = Semantics::new()
                .container(true)
                .role(SemanticsRole::TreeItem)
                .level(level)
                .position_in_set(row.position)
                .size_of_set(SetSize::Known(row.sibling_count));
            if row.has_children {
                semantics = semantics.expanded(tree_row.is_expanded);
            }
            if let Some(is_selected) = &selected {
                semantics = semantics.selected(is_selected(&row.node));
            }
            if let Some(label_of) = &row_label {
                semantics = semantics.label(label_of(&row.node));
            }
            let inner = ExcludeFocus::new(row_builder(&tree_row)).excluding(hidden_by_a_reveal);
            let content = if focusable {
                let node = row.node.clone();
                let has_children = row.has_children;
                let is_expanded = tree_row.is_expanded;
                let key_controller = controller.clone();
                let (expand_key, collapse_key) = match direction {
                    TextDirection::Ltr => (NamedKey::ArrowRight, NamedKey::ArrowLeft),
                    TextDirection::Rtl => (NamedKey::ArrowLeft, NamedKey::ArrowRight),
                };
                let with_keys = Focus::new(inner)
                    .can_request_focus(false)
                    .on_key_event(move |_ctx, event| {
                        // A chord is a command of the application (Alt+Left goes back), and a
                        // composition owns its own arrows.
                        if !has_children
                            || !matches!(event.state, KeyState::Down(_))
                            || event.composition == ImeComposition::Active
                            || !command_modifiers(event.modifiers).is_empty()
                        {
                            return KeyEventResult::Ignored;
                        }
                        match event.key {
                            Key::Named(key) if key == expand_key && !is_expanded => {
                                let _ = key_controller.expand(&node);
                                KeyEventResult::Handled
                            }
                            Key::Named(key) if key == collapse_key && is_expanded => {
                                let _ = key_controller.collapse(&node);
                                KeyEventResult::Handled
                            }
                            _ => KeyEventResult::Ignored,
                        }
                    })
                    .boxed();
                ListItemFocus::new(index, semantics.child(with_keys).boxed(), false).boxed()
            } else {
                semantics.child(inner).boxed()
            };
            Some(
                KeyedRow {
                    key: ValueKey::new(row.node.clone()),
                    child: content,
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
        // The sliver declares a `Tree` collection whose members are the visible
        // rows, while each row carries its own sibling position and set size.
        let sliver = SliverTree::new(
            SliverTreeConfig::new(revision, view.indentation, reveals),
            builder,
        )
        .find_index_by_key(find)
        .boxed();
        if focusable {
            let config = ListFocusConfig {
                item_count,
                axis: Axis::Vertical,
                reversed: false,
                position: None,
                extent_estimate: 0.0,
                empty_list_label: view.empty_label.clone(),
                sliver: true,
                grid: false,
            };
            FocusableList::new(config, sliver).boxed()
        } else {
            sliver
        }
    }

    fn dispose(&mut self) {
        self.let_go_of_controllers();
        // A driver's `Drop` disposes its clock: every animation is released once the model is
        // not borrowed.
        commit_model(&self.model, |model| {
            for reveal in std::mem::take(&mut model.reveals) {
                model.retire(reveal);
            }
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
