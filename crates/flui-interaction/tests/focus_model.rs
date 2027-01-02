//! A focus tree beside a model of who holds the focus, over random trees and random changes of them.
//!
//! A case is a tree of plain nodes and scopes and a list of steps: a node put in, taken out or
//! moved, one that stops taking the focus or takes it again, a request, a Tab either way, a scope
//! entered. After each step the model says who holds the focus. Beside it stand the listeners: the
//! manager's hear a chain of moves that ends where the focus is, and what a node's listener last
//! read of its node is still so.
//!
//! The model does not know which descendant a scope remembers, so it holds only that a scope is
//! entered at one that can take the focus, and that an entry made out of the tree lands on one of
//! them or on none. Between a removal and the end of its frame comes a request, a release or the
//! node put back; any other step ends the frame first.
//!
//! Not here: places on the screen (Tab follows the tree), groups, units, overrides and arrows,
//! which are `focus_tree`' and `focus_keys`'; a node
//! replaced, an `autofocus` that takes a provisional focus, the cause of a move, a listener that
//! moves the focus, a closed manager.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::Subscription;
use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_interaction::focus::{
    FocusManager, FocusNode, FocusRequestOutcome, FocusScopeNode, TraversalEdgeBehavior,
};
use proptest::{collection::vec, prelude::*, sample::select};

/// Node 0 is the root scope of the manager; 1, 4 and 7 are scopes too.
const NODES: usize = 10;

#[derive(Clone, Copy, Debug)]
enum Step {
    /// Attaches a node that has no parent, or moves one that has.
    Put(usize, usize),
    Detach(usize),
    Can(usize, bool),
    Descendants(usize, bool),
    Skip(usize, bool),
    Request(usize),
    Unfocus,
    Next,
    Previous,
    /// Enters a scope, as a page does that is shown.
    Enter(usize),
}

/// What comes after a removal of the focused node, before the frame ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After {
    End,
    /// The node put back where it was, last.
    PutBack,
    /// The next step, where it asks for the focus or releases it.
    Next,
}

type Turn = (Step, After);

fn step() -> impl Strategy<Value = Step> {
    let node = || 1..NODES;
    prop_oneof![
        4 => (node(), 0..NODES).prop_map(|(node, parent)| Step::Put(node, parent)),
        3 => node().prop_map(Step::Detach),
        2 => (node(), any::<bool>()).prop_map(|(node, can)| Step::Can(node, can)),
        2 => (0..NODES, any::<bool>()).prop_map(|(node, can)| Step::Descendants(node, can)),
        1 => (node(), any::<bool>()).prop_map(|(node, skip)| Step::Skip(node, skip)),
        // A scope asked for holds the focus itself, unless it waited and one came.
        4 => node().prop_map(Step::Request),
        1 => Just(Step::Unfocus),
        3 => Just(Step::Next),
        3 => Just(Step::Previous),
        2 => select(vec![0, 1, 4, 7]).prop_map(Step::Enter),
    ]
}

fn edge() -> impl Strategy<Value = TraversalEdgeBehavior> {
    select(vec![
        TraversalEdgeBehavior::ClosedLoop,
        TraversalEdgeBehavior::ParentScope,
        TraversalEdgeBehavior::Stop,
        TraversalEdgeBehavior::LeaveView,
    ])
}

/// Where the model says the focus is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum FocusHolder {
    /// On this node, or on none.
    By(Option<usize>),
    /// On a descendant of this scope that can take it, whichever the scope remembers.
    In(usize),
    /// There, or on none: Tab stops nowhere in the scope, and what it remembers may be a node that
    /// Tab skips.
    PerhapsIn(usize),
}

/// Whether a scope waits for its first focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Waits {
    No,
    Yes,
    /// The focus went from it elsewhere: it waits again once it holds the focus itself.
    Left,
    /// Out of the tree, where one came that Tab skips, which the scope asked for if it remembers it,
    /// or where the way to one was cleared with nothing said to the scope.
    Perhaps,
}

impl Waits {
    /// The focus went from the scope.
    fn left(self) -> Self {
        if self == Self::Yes { Self::Left } else { self }
    }
}

#[derive(Clone, Debug)]
struct Model {
    parent: [Option<usize>; NODES],
    children: Vec<Vec<usize>>,
    can: [bool; NODES],
    descendants: [bool; NODES],
    skip: [bool; NODES],
    edges: [TraversalEdgeBehavior; NODES],
    /// Requests made while a node was in no live tree.
    asked: [bool; NODES],
    /// Scopes entered with nothing in them to focus: the first that comes gets it.
    waits: [Waits; NODES],
    /// A scope that waits out of the tree asks for one of these as they come, and it alone knows which.
    maybe: [bool; NODES],
    primary: Option<usize>,
}

fn is_scope(node: usize) -> bool {
    matches!(node, 0 | 1 | 4 | 7)
}

impl Model {
    fn ancestors(&self, node: usize) -> impl Iterator<Item = usize> {
        std::iter::successors(self.parent[node], |&node| self.parent[node])
    }

    fn below(&self, node: usize, top: usize) -> bool {
        self.ancestors(node).any(|ancestor| ancestor == top)
    }

    fn live(&self, node: usize) -> bool {
        node == 0 || self.below(node, 0)
    }

    fn lets_in(&self, node: usize) -> bool {
        self.descendants[node] && (self.can[node] || !is_scope(node))
    }

    fn takes(&self, node: usize) -> bool {
        self.can[node] && self.ancestors(node).all(|it| self.lets_in(it))
    }

    fn scope_of(&self, node: usize) -> Option<usize> {
        self.ancestors(node).find(|&it| is_scope(it))
    }

    /// The nodes below `top` in the order of the tree.
    fn order(&self, top: usize) -> Vec<usize> {
        let mut order = Vec::new();
        for &child in &self.children[top] {
            order.push(child);
            order.extend(self.order(child));
        }
        order
    }

    fn tab_stop(&self, node: usize) -> bool {
        !is_scope(node) && !self.skip[node] && self.takes(node)
    }

    /// Where a Tab goes from the focus.
    fn tab(&self, forward: bool) -> Option<usize> {
        let mut cursor = self.primary;
        let mut scope = match self.primary {
            Some(node) if is_scope(node) => {
                cursor = None;
                node
            }
            Some(node) => self.scope_of(node).expect("a live node is in a scope"),
            None => 0,
        };
        loop {
            let mut order: Vec<_> = self.order(scope);
            order.retain(|&node| self.tab_stop(node));
            // A node Tab skips and that has no place on the screen counts as the last.
            if let Some(cursor) = cursor
                && !order.contains(&cursor)
            {
                order.push(cursor);
            }
            if !forward {
                order.reverse();
            }
            let past = cursor.map_or(0, |cursor| {
                1 + order
                    .iter()
                    .position(|&it| it == cursor)
                    .expect("put there")
            });
            let stop = |&&node: &&usize| self.tab_stop(node);
            if let Some(&next) = order[past..].iter().find(stop) {
                return Some(next);
            }
            match self.edges[scope] {
                TraversalEdgeBehavior::ParentScope if scope != 0 => {
                    scope = self.scope_of(scope).expect("the root is a scope");
                }
                TraversalEdgeBehavior::Stop => return self.primary,
                TraversalEdgeBehavior::LeaveView => return None,
                _ => return order.iter().find(stop).copied().or(self.primary),
            }
        }
    }

    /// The focus went to `node`.
    fn hold(&mut self, node: usize) {
        self.primary = Some(node);
        if self.waits[node] == Waits::Left {
            self.waits[node] = Waits::Yes;
        }
        self.settle_around(node);
    }

    /// A focus on `node`, for a moment even, is what the scopes around it waited for.
    fn settle_around(&mut self, node: usize) {
        let mut around = self.parent[node];
        while let Some(scope) = around {
            self.waits[scope] = Waits::No;
            around = self.parent[scope];
        }
    }

    /// Where the focus is once `node` was asked for: a scope that waits sends it on to one that came
    /// while it was left, or that it is known to have sent it to (`inside`).
    fn asked_to_hold(&mut self, node: usize, inside: bool) -> FocusHolder {
        if !matches!(self.waits[node], Waits::Yes | Waits::Left) {
            return FocusHolder::By(Some(node));
        }
        if inside || self.order(node).into_iter().any(|it| self.tab_stop(it)) {
            self.waits[node] = Waits::No;
            return FocusHolder::In(node);
        }
        self.waits[node] = Waits::Yes;
        FocusHolder::By(Some(node))
    }

    /// `node` was taken out of a tree that barred what is in it: a scope there that waits asks only
    /// once something else changes.
    fn free_what_was_barred(&mut self, node: usize) {
        for scope in std::iter::once(node).chain(self.order(node)) {
            let mut below = self.order(scope).into_iter();
            if self.waits[scope] == Waits::Yes && below.any(|it| !is_scope(it) && self.takes(it)) {
                self.waits[scope] = Waits::Perhaps;
            }
        }
    }

    /// A scope that waits out of the tree asks for one as soon as one can take the focus.
    fn settle_what_waits_outside(&mut self) {
        for node in 0..NODES {
            self.maybe[node] &= !self.live(node);
        }
        for scope in 0..NODES {
            if matches!(self.waits[scope], Waits::No | Waits::Left) || self.live(scope) {
                continue;
            }
            let mut below = self.order(scope);
            below.retain(|&it| !is_scope(it) && self.takes(it));
            if below.is_empty() {
                continue;
            }
            self.asked[scope] = false;
            let stops = below.iter().any(|&it| self.tab_stop(it));
            if stops && self.waits[scope] == Waits::Yes {
                self.waits[scope] = Waits::No;
            } else {
                self.waits[scope] = Waits::Perhaps;
                self.maybe[scope] = true;
            }
            for it in below {
                self.maybe[it] = true;
            }
        }
    }
}

/// What a listener reads of its node.
type Read = (bool, bool, bool, bool);

/// Where the focus last went, and how often it moved.
#[derive(Default)]
struct FocusListener {
    to: RefCell<Option<Weak<FocusNode>>>,
    moves: Cell<u64>,
}

fn read(node: &FocusNode) -> Read {
    (
        node.has_focus(),
        node.has_primary_focus(),
        node.can_request_focus(),
        node.skip_traversal(),
    )
}

struct Reached {
    settled: Goal,
    put_back: Goal,
    replaced: Goal,
    asked: Goal,
    waited: Goal,
    left_scope: Goal,
    left_view: Goal,
    moved: Goal,
}

struct Tree {
    manager: Rc<FocusManager>,
    nodes: Vec<Rc<FocusNode>>,
    scopes: Vec<Option<Rc<FocusScopeNode>>>,
    /// What each node's listener last read.
    told: Rc<RefCell<Vec<Read>>>,
    /// Where the manager's listener last heard the focus go, and how often it heard.
    focus_listener: Rc<FocusListener>,
    _listeners: Vec<Subscription>,
    model: Model,
}

impl Tree {
    fn new(edges: &[TraversalEdgeBehavior]) -> Self {
        let manager = FocusManager::new();
        let mut nodes = vec![Rc::clone(manager.root_scope().as_focus_node())];
        let mut scopes = vec![Some(Rc::clone(manager.root_scope()))];
        for node in 1..NODES {
            let scope = is_scope(node).then(FocusScopeNode::new);
            nodes.push(match &scope {
                Some(scope) => Rc::clone(scope.as_focus_node()),
                None => FocusNode::new(),
            });
            scopes.push(scope);
        }
        let mut behaviors = [TraversalEdgeBehavior::ClosedLoop; NODES];
        for (scope, edge) in scopes.iter().flatten().zip(edges) {
            scope.set_traversal_edge_behavior(*edge);
            let at = nodes.iter().position(|node| node.id() == scope.id());
            behaviors[at.expect("one of the nodes")] = *edge;
        }
        let told = Rc::new(RefCell::new(nodes.iter().map(|node| read(node)).collect()));
        let mut listeners: Vec<_> = nodes
            .iter()
            .enumerate()
            .map(|(at, node)| {
                let (told, me): (Rc<RefCell<Vec<Read>>>, _) =
                    (Rc::clone(&told), Rc::downgrade(node));
                node.subscribe(move || {
                    let now = read(&me.upgrade().expect("a node tells while it lives"));
                    told.borrow_mut()[at] = now;
                })
            })
            .collect();
        let focus_listener: Rc<FocusListener> = Rc::default();
        let hears = Rc::clone(&focus_listener);
        listeners.push(manager.listen(move |from, to| {
            let last = hears.to.borrow().as_ref().and_then(Weak::upgrade);
            let id = |node: &Option<Rc<FocusNode>>| node.as_ref().map(|node| node.id());
            assert_eq!(
                id(&from),
                id(&last),
                "a move begins where the last one ended"
            );
            assert_ne!(id(&from), id(&to), "a move goes somewhere");
            *hears.to.borrow_mut() = to.as_ref().map(Rc::downgrade);
            hears.moves.set(hears.moves.get() + 1);
        }));
        Self {
            manager,
            model: Model {
                parent: [None; NODES],
                children: vec![Vec::new(); NODES],
                can: std::array::from_fn(|at| nodes[at].can_request_focus()),
                descendants: [true; NODES],
                skip: std::array::from_fn(|at| nodes[at].skip_traversal()),
                edges: behaviors,
                asked: [false; NODES],
                waits: [Waits::No; NODES],
                maybe: [false; NODES],
                primary: None,
            },
            nodes,
            scopes,
            told,
            focus_listener,
            _listeners: listeners,
        }
    }

    fn primary(&self) -> Option<usize> {
        let primary = self.manager.primary_focus()?;
        self.nodes
            .iter()
            .position(|node| Rc::ptr_eq(node, &primary))
    }

    /// Puts `node` last below `parent`; what the model says of the focus then.
    fn put(&mut self, node: usize, parent: usize) -> Option<FocusHolder> {
        let model = &mut self.model;
        // A cycle, or a live node put below one that is in no live tree.
        if node == parent || model.below(parent, node) || (model.live(node) && !model.live(parent))
        {
            assert!(self.nodes[parent].adopt_node(&self.nodes[node]).is_err());
            return None;
        }
        let was_live = model.live(node);
        if model.parent[node] == Some(parent) {
            // Where it is already.
            return None;
        }
        if let Some(old) = model.parent[node].replace(parent) {
            model.children[old].retain(|&child| child != node);
        }
        model.children[parent].push(node);
        let attached = self.nodes[parent].adopt_node(&self.nodes[node]);
        let _ = attached.expect("no cycle, one manager");
        let model = &mut self.model;
        let mut held = model.primary;
        if !model.live(node) {
            return None;
        }
        if held.is_some_and(|held| !model.takes(held)) {
            held = None;
        }
        if !was_live {
            // A widget reads its node as it puts it in.
            for it in std::iter::once(node).chain(model.order(node)) {
                self.told.borrow_mut()[it] = read(&self.nodes[it]);
            }
            let mut expected = FocusHolder::By(held);
            for it in std::iter::once(node).chain(model.order(node)) {
                if !std::mem::take(&mut model.asked[it]) || !model.takes(it) {
                    continue;
                }
                if let FocusHolder::By(Some(before)) = expected {
                    // Held for a moment only.
                    model.waits[before] = model.waits[before].left();
                }
                if model.waits[it] != Waits::No && model.waits[it] != Waits::Perhaps {
                    for inside in model.order(it) {
                        model.maybe[inside] |= !is_scope(inside) && model.takes(inside);
                    }
                }
                expected = model.asked_to_hold(it, false);
                model.settle_around(it);
            }
            return Some(expected);
        }
        Some(FocusHolder::By(held))
    }

    /// Takes `node` out; where the focus goes at the end of the frame.
    fn detach(&mut self, node: usize) -> Option<FocusHolder> {
        if !self.model.live(node) || node == 0 {
            return None;
        }
        // Holding it anew: a hold ends as the tree above is taken out.
        let above = self.model.parent[node].expect("a live node has a parent");
        let held = self.nodes[above].adopt_node(&self.nodes[node]);
        let _ = held.expect("where it is").detach();
        let model = &mut self.model;
        let before = model.clone();
        let parent = model.parent[node].take().expect("a live node has a parent");
        model.children[parent].retain(|&child| child != node);
        model.free_what_was_barred(node);
        let held = before
            .primary
            .filter(|&held| held == node || before.below(held, node))?;
        let scope = before.scope_of(held).expect("a live node is in a scope");
        let scope = if is_scope(held) || scope == node || before.below(scope, node) {
            before.scope_of(node).expect("a live node is in a scope")
        } else {
            // The next in the tree, or the first.
            let order = before.order(scope);
            let at = order.iter().position(|&it| it == held).expect("in there");
            let stops = |order: &[usize]| {
                order
                    .iter()
                    .copied()
                    .find(|&it| self.model.live(it) && self.model.tab_stop(it))
            };
            return Some(FocusHolder::By(
                stops(&order[at..]).or_else(|| stops(&order)),
            ));
        };
        let any = self
            .model
            .order(scope)
            .into_iter()
            .any(|it| self.model.tab_stop(it));
        Some(if any {
            FocusHolder::In(scope)
        } else {
            FocusHolder::PerhapsIn(scope)
        })
    }

    fn follow(&mut self, step: Step) -> Option<FocusHolder> {
        match step {
            Step::Put(node, parent) => self.put(node, parent),
            Step::Detach(node) => self.detach(node),
            Step::Can(node, can) => {
                self.nodes[node].set_can_request_focus(can);
                self.model.can[node] = can;
                self.kept()
            }
            Step::Descendants(node, can) => {
                self.nodes[node].set_descendants_are_focusable(can);
                self.model.descendants[node] = can;
                self.kept()
            }
            Step::Skip(node, skip) => {
                self.nodes[node].set_skip_traversal(skip);
                self.model.skip[node] = skip;
                None
            }
            Step::Request(node) => {
                if self.model.waits[node] == Waits::Perhaps {
                    return None;
                }
                let outcome = self.nodes[node].request_focus();
                let (takes, live) = (self.model.takes(node), self.model.live(node));
                let expected = match (takes, live) {
                    (false, _) => FocusRequestOutcome::Rejected,
                    (true, false) => FocusRequestOutcome::Queued,
                    (true, true) => FocusRequestOutcome::Focused,
                };
                assert_eq!(outcome, expected, "the answer to a request");
                self.model.asked[node] |= takes && !live;
                (takes && live).then(|| {
                    // One that Tab skips may be what the scope remembers.
                    let inside = self.primary().is_some_and(|it| self.model.below(it, node));
                    self.model.asked_to_hold(node, inside)
                })
            }
            Step::Unfocus => {
                self.manager.unfocus();
                Some(FocusHolder::By(None))
            }
            Step::Next | Step::Previous => {
                let forward = matches!(step, Step::Next);
                self.manager.settle_orphaned_focus();
                self.model.primary = self.primary();
                let to = self.model.tab(forward);
                let moved = if forward {
                    self.manager.focus_next()
                } else {
                    self.manager.focus_previous()
                };
                if to != self.model.primary || to.is_none() {
                    assert_eq!(moved, to.is_some(), "whether a Tab went somewhere");
                }
                Some(FocusHolder::By(to))
            }
            Step::Enter(scope) => {
                // Out of the tree it may ask for a node it remembers and Tab skips: it alone knows.
                let model = &self.model;
                let below = model.order(scope);
                let skipped = |&&it: &&usize| !is_scope(it) && model.takes(it) && model.skip[it];
                if !model.live(scope) && below.iter().any(|it| skipped(&it)) {
                    return None;
                }
                let _ = self.scopes[scope]
                    .as_ref()
                    .expect("a scope")
                    .set_first_focus();
                let model = &mut self.model;
                if !model.live(scope) {
                    let any = below.iter().any(|&it| model.tab_stop(it));
                    model.asked[scope] = !any && (model.asked[scope] || model.takes(scope));
                    model.waits[scope] = Waits::Yes;
                    return None;
                }
                let order = model.order(scope);
                if order.iter().any(|&it| model.tab_stop(it)) {
                    return Some(FocusHolder::In(scope));
                }
                model.waits[scope] = Waits::Yes;
                // A remembered node that Tab skips may still take it.
                if self.primary().is_some_and(|it| self.model.below(it, scope)) {
                    return Some(FocusHolder::In(scope));
                }
                self.model
                    .takes(scope)
                    .then_some(FocusHolder::By(Some(scope)))
            }
        }
    }

    /// The focus stays where it is, unless its node takes it no more.
    fn kept(&self) -> Option<FocusHolder> {
        let held = self.model.primary?;
        (!self.model.takes(held)).then_some(FocusHolder::By(None))
    }

    /// Whether `next` says where the focus goes with `node` taken out just before it.
    fn replaces(&self, next: Step, node: usize) -> bool {
        match next {
            Step::Request(to) => {
                let model = &self.model;
                let known = model.waits[to] != Waits::Perhaps;
                known && to != node && !model.below(to, node) && model.live(to) && model.takes(to)
            }
            Step::Unfocus => true,
            _ => false,
        }
    }

    /// One step and the end of its frame.
    fn turn(&mut self, step: Step, reached: &Reached) {
        let before = self.model.clone();
        let expected = self.follow(step);
        self.settle(step, expected, reached);
        let (from, to) = (before.primary, self.model.primary);
        match step {
            Step::Detach(_) => reached.settled.reach_if(from != to && to.is_some()),
            Step::Put(node, _) => {
                let was_live = before.live(node);
                reached
                    .asked
                    .reach_if(!was_live && before.asked[node] && to == Some(node));
                let elsewhere = was_live && before.parent[node] != self.model.parent[node];
                reached
                    .moved
                    .reach_if(elsewhere && from == Some(node) && to == from);
            }
            Step::Next | Step::Previous => {
                let left = |from, to| {
                    let scope = before.scope_of(from);
                    scope.is_some_and(|scope| !before.below(to, scope))
                };
                reached
                    .left_scope
                    .reach_if(from.zip(to).is_some_and(|(from, to)| left(from, to)));
                reached
                    .left_view
                    .reach_if(from.is_some_and(is_scope) && to.is_none());
            }
            _ => {}
        }
    }

    fn settle(&mut self, step: Step, expected: Option<FocusHolder>, reached: &Reached) {
        self.manager.settle_orphaned_focus();
        self.check(step, expected, reached);
    }

    /// Holds the tree to `expected`, or to the model as it was. A node that `step` lets in may be
    /// the one a scope waited for.
    fn check(&mut self, step: Step, expected: Option<FocusHolder>, reached: &Reached) {
        let now = self.primary();
        let was = self.model.primary;
        let expected = expected.unwrap_or(FocusHolder::By(was));
        let model = &self.model;
        let lets_in = matches!(
            step,
            Step::Put(..) | Step::Can(..) | Step::Descendants(..) | Step::Skip(..)
        );
        let as_expected = match expected {
            FocusHolder::By(node) => now == node,
            FocusHolder::In(scope) => now.is_some_and(|it| model.below(it, scope) && !is_scope(it)),
            FocusHolder::PerhapsIn(scope) => {
                now.is_none_or(|it| model.below(it, scope) && !is_scope(it))
            }
        };
        let due = |scope: &usize| {
            model.waits[*scope] == Waits::Yes
                && model.live(*scope)
                && model.order(*scope).iter().any(|&it| model.tab_stop(it))
        };
        // One the focus came into with what holds it has what it waited for.
        let has_it = |scope: &usize| now.is_some_and(|it| model.below(it, *scope));
        let due: Vec<_> = (0..NODES).filter(|it| due(it) && !has_it(it)).collect();
        let waited = lets_in
            && now.is_some_and(|it| {
                let waits =
                    |scope: usize| matches!(model.waits[scope], Waits::Yes | Waits::Perhaps);
                model.maybe[it] || (!is_scope(it) && model.ancestors(it).any(waits))
            });
        // A request met in the same step may come before what a scope waited for, or after it.
        let asked = as_expected && was != now;
        assert!(
            waited || asked || (as_expected && due.is_empty()),
            "the focus is on {now:?}, not {expected:?}, and {due:?} wait no more, in {model:?}"
        );
        reached.waited.reach_if(waited && !as_expected);
        for scope in due {
            self.model.waits[scope] = Waits::No;
        }
        if let Some(was) = was.filter(|&was| Some(was) != now && is_scope(was)) {
            // Left while it could have kept the focus.
            if self.model.live(was) && self.model.takes(was) {
                self.model.waits[was] = self.model.waits[was].left();
            }
        }
        let model = &self.model;
        if let Some(now) = now {
            assert!(model.live(now), "{now} holds the focus and is in no tree");
            assert!(model.takes(now), "{now} holds the focus and takes none");
            assert!(
                model.waits[now] != Waits::Yes
                    || !model.order(now).into_iter().any(|it| model.tab_stop(it)),
                "the scope {now} waits beside one that would take the focus"
            );
            self.model.hold(now);
        } else {
            self.model.primary = None;
        }
        self.model.settle_what_waits_outside();
        self.check_listeners();
    }

    fn check_listeners(&self) {
        let last = self
            .focus_listener
            .to
            .borrow()
            .as_ref()
            .and_then(Weak::upgrade);
        assert_eq!(
            last.map(|node| node.id()),
            self.manager.primary_focus().map(|node| node.id()),
            "the last move that was heard"
        );
        assert_eq!(
            self.focus_listener.moves.get(),
            self.manager.transitions(),
            "each move is heard"
        );
        for (at, node) in self.nodes.iter().enumerate() {
            let told = self.told.borrow()[at];
            let truth = read(node);
            if at == 0 || !self.model.live(at) {
                // A node without a parent tells its listeners nothing.
            } else {
                assert_eq!(
                    told, truth,
                    "what the listener of {at} last read (focus, primary, can, skip)"
                );
            }
            assert_eq!(
                truth.2,
                self.model.takes(at),
                "whether {at} takes the focus"
            );
        }
    }
}

#[test]
fn a_focus_tree_does_what_the_model_of_it_says() {
    let goals = Goals::new();
    let reached = Reached {
        settled: goals.must("a removed focus went on to another node"),
        put_back: goals.must("a removed focus was put back in its frame and kept"),
        replaced: goals.must("a request in the frame of a removal had the focus"),
        asked: goals.must("a request made out of the tree was met in it"),
        waited: goals.must("a scope that waited got the focus into it"),
        left_scope: goals.must("a Tab left a scope"),
        left_view: goals.must("a Tab left the view from a scope with nothing to enter"),
        moved: goals.must("the focused node moved and kept the focus"),
    };
    let after =
        prop_oneof![6 => Just(After::End), 1 => Just(After::PutBack), 2 => Just(After::Next)];
    let turns = vec((step(), after), 1..24);
    let start = vec(0..NODES, NODES - 1);
    proptest!(ProptestConfig::with_cases(cases(4096)), |(edges in vec(edge(), 4), start in start, turns in turns)| {
        let mut tree = Tree::new(&edges);
        for (at, parent) in start.iter().enumerate() {
            tree.turn(Step::Put(at + 1, parent % (at + 1)), &reached);
        }
        let mut turns: std::iter::Peekable<std::vec::IntoIter<Turn>> = turns.into_iter().peekable();
        while let Some((step, after)) = turns.next() {
            let next = turns.peek().map(|&(next, _)| next);
            match (step, after) {
                (Step::Detach(node), After::PutBack) => {
                    let Some(parent) = tree.model.parent[node] else { continue };
                    let held = tree.model.primary;
                    if tree.detach(node).is_some() {
                        tree.turn(Step::Put(node, parent), &reached);
                        reached.put_back.reach_if(tree.model.primary == held);
                    } else {
                        tree.settle(step, None, &reached);
                    }
                }
                (Step::Detach(node), After::Next) if next.is_some_and(|next| tree.replaces(next, node)) => {
                    let removed = tree.detach(node).is_some();
                    let (next, _) = turns.next().expect("just seen");
                    tree.turn(next, &reached);
                    reached.replaced.reach_if(removed && tree.model.primary.is_some());
                }
                _ => tree.turn(step, &reached),
            }
        }
    });
}
