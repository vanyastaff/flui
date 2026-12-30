//! A focus tree beside a model of who holds the focus, over random trees and random changes of them.
//!
//! A case is a tree of plain nodes and scopes and a list of steps: a node put in, taken out or
//! moved, one that stops taking the focus or takes it again, a request, a Tab either way, a scope
//! entered. After each step the model says who holds the focus. Beside it stand the listeners: the
//! manager's hear a chain of moves that ends where the focus is, and what a node's listener last
//! read of its node is still so.
//!
//! The model leaves one choice to the tree: which descendant a scope remembers. It holds that a
//! scope is entered at one that can take the focus. No node has a place on the screen here, so Tab
//! follows the tree; places, groups, units and overrides are `focus_invariants`' and `focus_keys`'.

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

/// A step, and whether the frame ends after it: a removed focus is settled there.
type Turn = (Step, bool);

fn step() -> impl Strategy<Value = Step> {
    let node = || 1..NODES;
    prop_oneof![
        4 => (node(), 0..NODES).prop_map(|(node, parent)| Step::Put(node, parent)),
        3 => node().prop_map(Step::Detach),
        2 => (node(), any::<bool>()).prop_map(|(node, can)| Step::Can(node, can)),
        2 => (0..NODES, any::<bool>()).prop_map(|(node, can)| Step::Descendants(node, can)),
        1 => (node(), any::<bool>()).prop_map(|(node, skip)| Step::Skip(node, skip)),
        // A scope is entered, not asked for.
        4 => select(vec![2, 3, 5, 6, 8, 9]).prop_map(Step::Request),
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
enum Held {
    /// On this node, or on none.
    By(Option<usize>),
    /// On a descendant of this scope that can take it, whichever the scope remembers.
    In(usize),
    /// There, or on none: Tab stops nowhere in the scope, and what it remembers may be a node that
    /// Tab skips.
    PerhapsIn(usize),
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
    waiting: [bool; NODES],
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

    /// The focus went to `node`: the scopes around it have what they waited for.
    fn hold(&mut self, node: usize) {
        self.primary = Some(node);
        for scope in self.ancestors(node).collect::<Vec<_>>() {
            self.waiting[scope] = false;
        }
    }
}

/// What a listener reads of its node.
type Read = (bool, bool, bool, bool);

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
    asked: Goal,
    waited: Goal,
    left_scope: Goal,
    moved: Goal,
}

struct Tree {
    manager: Rc<FocusManager>,
    nodes: Vec<Rc<FocusNode>>,
    scopes: Vec<Option<Rc<FocusScopeNode>>>,
    /// What each node's listener last read.
    told: Rc<RefCell<Vec<Read>>>,
    /// Where the manager's listener last heard the focus go, and how often it heard.
    heard: Rc<(RefCell<Option<Weak<FocusNode>>>, Cell<u64>)>,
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
        let heard: Rc<(RefCell<Option<Weak<FocusNode>>>, Cell<u64>)> = Rc::default();
        let hears = Rc::clone(&heard);
        listeners.push(manager.listen(move |from, to| {
            let last = hears.0.borrow().as_ref().and_then(Weak::upgrade);
            let id = |node: &Option<Rc<FocusNode>>| node.as_ref().map(|node| node.id());
            assert_eq!(
                id(&from),
                id(&last),
                "a move begins where the last one ended"
            );
            assert_ne!(id(&from), id(&to), "a move goes somewhere");
            *hears.0.borrow_mut() = to.as_ref().map(Rc::downgrade);
            hears.1.set(hears.1.get() + 1);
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
                waiting: [false; NODES],
                maybe: [false; NODES],
                primary: None,
            },
            nodes,
            scopes,
            told,
            heard,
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
    fn put(&mut self, node: usize, parent: usize) -> Option<Held> {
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
            for it in std::iter::once(node).chain(model.order(node)) {
                if std::mem::take(&mut model.asked[it]) && model.takes(it) {
                    held = Some(it);
                }
            }
        }
        Some(Held::By(held))
    }

    /// Takes `node` out; where the focus goes at the end of the frame.
    fn detach(&mut self, node: usize) -> Option<Held> {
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
            return Some(Held::By(stops(&order[at..]).or_else(|| stops(&order))));
        };
        let any = self
            .model
            .order(scope)
            .into_iter()
            .any(|it| self.model.tab_stop(it));
        Some(if any {
            Held::In(scope)
        } else {
            Held::PerhapsIn(scope)
        })
    }

    fn follow(&mut self, step: Step) -> Option<Held> {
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
                let outcome = self.nodes[node].request_focus();
                let (takes, live) = (self.model.takes(node), self.model.live(node));
                let expected = match (takes, live) {
                    (false, _) => FocusRequestOutcome::Rejected,
                    (true, false) => FocusRequestOutcome::Queued,
                    (true, true) => FocusRequestOutcome::Focused,
                };
                assert_eq!(outcome, expected, "the answer to a request");
                self.model.asked[node] |= takes && !live;
                (takes && live).then_some(Held::By(Some(node)))
            }
            Step::Unfocus => {
                self.manager.unfocus();
                Some(Held::By(None))
            }
            Step::Next | Step::Previous => {
                let forward = matches!(step, Step::Next);
                self.manager.settle_orphaned_focus();
                self.model.primary = self.primary();
                let to = self.model.tab(forward);
                if forward {
                    self.manager.focus_next();
                } else {
                    self.manager.focus_previous();
                }
                Some(Held::By(to))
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
                    model.asked[scope] |= !any && model.takes(scope);
                    model.waiting[scope] = true;
                    return None;
                }
                let order = model.order(scope);
                if order.iter().any(|&it| model.tab_stop(it)) {
                    return Some(Held::In(scope));
                }
                model.waiting[scope] = true;
                // A remembered node that Tab skips may still take it.
                if self.primary().is_some_and(|it| self.model.below(it, scope)) {
                    return Some(Held::In(scope));
                }
                self.model.takes(scope).then_some(Held::By(Some(scope)))
            }
        }
    }

    /// The focus stays where it is, unless its node takes it no more.
    fn kept(&self) -> Option<Held> {
        let held = self.model.primary?;
        (!self.model.takes(held)).then_some(Held::By(None))
    }

    /// Holds the tree to `expected`, or to the model as it was.
    fn check(&mut self, expected: Option<Held>, reached: &Reached) {
        let now = self.primary();
        let expected = expected.unwrap_or(Held::By(self.model.primary));
        let model = &self.model;
        let as_expected = match expected {
            Held::By(node) => now == node,
            Held::In(scope) => now.is_some_and(|it| model.below(it, scope) && !is_scope(it)),
            Held::PerhapsIn(scope) => now.is_none_or(|it| model.below(it, scope) && !is_scope(it)),
        };
        // A scope that waits gets the first that comes, whatever the step was.
        let waited = now.is_some_and(|it| {
            !is_scope(it)
                && (model.maybe[it] || model.ancestors(it).any(|scope| model.waiting[scope]))
        });
        assert!(
            as_expected || waited,
            "the focus is on {now:?}, not {expected:?}, in {model:?}"
        );
        reached.waited.reach_if(waited && !as_expected);
        if let Some(now) = now {
            assert!(model.live(now), "{now} holds the focus and is in no tree");
            assert!(model.takes(now), "{now} holds the focus and takes none");
            assert!(
                !is_scope(now) || !model.order(now).into_iter().any(|it| model.tab_stop(it)),
                "the scope {now} holds the focus beside one that would take it"
            );
            self.model.hold(now);
        } else {
            self.model.primary = None;
        }
        let model = &mut self.model;
        for node in 0..NODES {
            model.maybe[node] &= !model.live(node);
        }
        for scope in 0..NODES {
            let below = model.order(scope);
            if model.waiting[scope]
                && !model.live(scope)
                && below.iter().any(|&it| model.tab_stop(it))
            {
                for it in below {
                    model.maybe[it] = true;
                }
            }
        }

        let last = self.heard.0.borrow().as_ref().and_then(Weak::upgrade);
        assert_eq!(
            last.map(|node| node.id()),
            self.manager.primary_focus().map(|node| node.id()),
            "the last move that was heard"
        );
        assert_eq!(
            self.heard.1.get(),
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
        asked: goals.must("a request made out of the tree was met in it"),
        waited: goals.must("a scope that waited got the focus into it"),
        left_scope: goals.must("a Tab left a scope"),
        moved: goals.must("the focused node moved and kept the focus"),
    };
    let turns = vec((step(), prop::bool::weighted(0.8)), 1..24);
    let start = vec(0..NODES, NODES - 1);
    proptest!(ProptestConfig::with_cases(cases(4096)), |(edges in vec(edge(), 4), start in start, turns in turns)| {
        let mut tree = Tree::new(&edges);
        let start = start.iter().enumerate().map(|(at, parent)| (Step::Put(at + 1, parent % (at + 1)), true));
        let turns: Vec<Turn> = start.chain(turns.iter().copied()).collect();
        let mut removed = None;
        for (step, ends) in turns {
            let before = tree.model.clone();
            if removed.is_some() {
                // One removal a frame: the rule of the first position is `focus_keys`'.
                tree.manager.settle_orphaned_focus();
                tree.check(removed.take(), &reached);
            }
            let expected = tree.follow(step);
            if matches!(step, Step::Detach(_)) && expected.is_some() && !ends {
                removed = expected;
                continue;
            }
            tree.manager.settle_orphaned_focus();
            tree.check(expected, &reached);
            let (from, to) = (before.primary, tree.model.primary);
            match step {
                Step::Detach(_) => reached.settled.reach_if(from != to && to.is_some()),
                Step::Put(node, _) => {
                    reached.asked.reach_if(!before.live(node) && before.asked[node] && to == Some(node));
                    reached.moved.reach_if(from == Some(node) && to == Some(node) && before.parent[node] != tree.model.parent[node]);
                }
                Step::Next | Step::Previous => reached.left_scope.reach_if(
                    from.zip(to).is_some_and(|(from, to)| {
                        before.scope_of(from).is_some_and(|scope| !before.below(to, scope))
                    }),
                ),
                _ => {}
            }
        }
    });
}
