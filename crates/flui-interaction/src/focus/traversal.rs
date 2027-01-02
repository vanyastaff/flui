//! Linear policy groups and spatial navigation over the existing focus tree.

use super::manager::FocusClosePanic;
use super::{
    FocusManager, FocusNode, FocusScopeNode, FocusTraversalPolicy, ResolvedStep,
    TraversalDirection, TraversalEdgeBehavior,
};
use crate::ids::FocusNodeId;
use flui_foundation::ShortSort as _;
use flui_foundation::geometry::Rect;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use std::{
    cmp::Ordering,
    rc::{Rc, Weak},
};

/// A spatial direction, independent of reading-order traversal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the four spatial directions of a plane"
)]
pub enum FocusDirection {
    /// Toward smaller vertical coordinates.
    Up,
    /// Toward larger vertical coordinates.
    Down,
    /// Toward smaller horizontal coordinates.
    Left,
    /// Toward larger horizontal coordinates.
    Right,
}

/// Weak explicit links for linear traversal; invalid links fall back to policy order.
#[derive(Debug, Clone, Default)]
pub struct FocusTraversalOverrides {
    next: Weak<FocusNode>,
    previous: Weak<FocusNode>,
}

impl FocusTraversalOverrides {
    /// Set the next target without keeping it alive.
    #[must_use]
    pub fn with_next(mut self, target: &Rc<FocusNode>) -> Self {
        self.next = Rc::downgrade(target);
        self
    }
    /// Set the previous target without keeping it alive.
    #[must_use]
    pub fn with_previous(mut self, target: &Rc<FocusNode>) -> Self {
        self.previous = Rc::downgrade(target);
        self
    }
    pub(super) fn target(&self, direction: TraversalDirection) -> Option<Rc<FocusNode>> {
        match direction {
            TraversalDirection::Forward => self.next.upgrade(),
            TraversalDirection::Backward => self.previous.upgrade(),
        }
    }
}

#[derive(Clone)]
pub(super) struct GroupConfig {
    pub policy: Rc<dyn FocusTraversalPolicy>,
    pub edge: TraversalEdgeBehavior,
}

pub(super) type GroupOrderCache = Vec<(FocusNodeId, Vec<FocusNodeId>)>;

struct GroupSnapshot {
    id: FocusNodeId,
    node: Rc<FocusNode>,
    config: GroupConfig,
}

/// Membership is frozen before any policy callback can mutate the tree.
pub(super) struct GroupOrderSnapshot {
    groups: Vec<GroupSnapshot>,
    group_by_id: FxHashMap<FocusNodeId, usize>,
    paths: FxHashMap<FocusNodeId, smallvec::SmallVec<[FocusNodeId; 4]>>,
}

impl GroupOrderSnapshot {
    pub(super) fn new(nodes: &[Rc<FocusNode>], boundary: &Rc<FocusNode>) -> Self {
        let groups: Vec<GroupSnapshot> = boundary
            .descendants()
            .filter_map(|node| {
                node.traversal_group_snapshot().map(|config| GroupSnapshot {
                    id: node.id(),
                    node,
                    config,
                })
            })
            .collect();
        if groups.is_empty() {
            return Self {
                groups,
                group_by_id: FxHashMap::default(),
                paths: FxHashMap::default(),
            };
        }
        let group_by_id: FxHashMap<FocusNodeId, usize> = groups
            .iter()
            .enumerate()
            .map(|(idx, group)| (group.id, idx))
            .collect();
        let paths = nodes
            .iter()
            .map(|node| {
                let mut path: smallvec::SmallVec<[FocusNodeId; 4]> = node
                    .ancestors()
                    .take_while(|parent| !Rc::ptr_eq(parent, boundary))
                    .filter(|parent| group_by_id.contains_key(&parent.id()))
                    .map(|parent| parent.id())
                    .collect();
                path.reverse();
                (node.id(), path)
            })
            .collect();
        Self {
            groups,
            group_by_id,
            paths,
        }
    }

    pub(super) fn order(
        &self,
        nodes: &mut Vec<Rc<FocusNode>>,
        cache: &mut GroupOrderCache,
        failure: &mut FocusClosePanic,
    ) {
        if self.groups.is_empty() {
            return;
        }
        self.order_at(nodes, 0, cache, failure);
    }

    fn order_at(
        &self,
        nodes: &mut Vec<Rc<FocusNode>>,
        depth: usize,
        cache: &mut GroupOrderCache,
        failure: &mut FocusClosePanic,
    ) {
        enum Slot {
            Node(Rc<FocusNode>),
            Group(usize),
        }

        // Bucket nodes by their group at `depth` in a single O(N) pass,
        // preserving the first-seen position of each group and ungrouped node.
        let mut slots = Vec::with_capacity(nodes.len());
        let mut buckets: Vec<(FocusNodeId, Vec<Rc<FocusNode>>)> = Vec::new();
        let mut bucket_index: FxHashMap<FocusNodeId, usize> = FxHashMap::default();
        for node in nodes.iter() {
            let group = self
                .paths
                .get(&node.id())
                .and_then(|path| path.get(depth))
                .copied();
            let Some(id) = group else {
                slots.push(Slot::Node(Rc::clone(node)));
                continue;
            };
            if let Some(&idx) = bucket_index.get(&id) {
                buckets[idx].1.push(Rc::clone(node));
            } else {
                let idx = buckets.len();
                bucket_index.insert(id, idx);
                buckets.push((id, vec![Rc::clone(node)]));
                slots.push(Slot::Group(idx));
            }
        }

        let mut output = Vec::with_capacity(nodes.len());
        for slot in slots {
            match slot {
                Slot::Node(node) => output.push(node),
                Slot::Group(idx) => {
                    let (id, members) = &mut buckets[idx];
                    let id = *id;
                    if let Some((_, order)) = cache.iter().find(|(cached, _)| *cached == id) {
                        let mut ranks: FxHashMap<FocusNodeId, usize> =
                            FxHashMap::with_capacity_and_hasher(
                                order.len(),
                                rustc_hash::FxBuildHasher,
                            );
                        for (rank, &node_id) in order.iter().enumerate() {
                            ranks.entry(node_id).or_insert(rank);
                        }
                        members.sort_short_by_key(|node| {
                            ranks.get(&node.id()).copied().unwrap_or(usize::MAX)
                        });
                    } else {
                        if let Some(&group_idx) = self.group_by_id.get(&id) {
                            let group = &self.groups[group_idx];
                            failure.run(|| {
                                group.config.policy.order(members);
                            });
                        }
                        self.order_at(members, depth + 1, cache, failure);
                        cache.push((id, members.iter().map(|node| node.id()).collect()));
                    }
                    output.append(members);
                }
            }
        }
        *nodes = output;
    }

    pub(super) fn retire(self, failure: &mut FocusClosePanic) {
        for group in self.groups {
            failure.retire(group.config.policy);
            failure.retire(group.node);
        }
    }
}

fn group_of(node: &Rc<FocusNode>) -> Option<Rc<FocusNode>> {
    node.ancestors()
        .take_while(|parent| !parent.is_scope())
        .find(|parent| parent.traversal_group_snapshot().is_some())
}

fn same_boundary(a: &Rc<FocusNode>, b: &Rc<FocusNode>) -> bool {
    match (group_of(a), group_of(b)) {
        (Some(a), Some(b)) => Rc::ptr_eq(&a, &b),
        (None, None) => match (a.enclosing_scope(), b.enclosing_scope()) {
            (Some(a), Some(b)) => Rc::ptr_eq(&a, &b),
            _ => false,
        },
        _ => false,
    }
}

fn eligible(manager: &FocusManager, node: &Rc<FocusNode>) -> bool {
    node.is_attached()
        && !node.is_scope()
        && node.can_request_focus()
        && !node.skip_traversal()
        && node
            .manager()
            .is_some_and(|owner| std::ptr::eq(owner.as_ref(), manager))
}

fn belongs_to(node: &Rc<FocusNode>, boundary: &Rc<FocusNode>) -> bool {
    node.ancestors().any(|parent| Rc::ptr_eq(&parent, boundary))
}

fn group_order(
    group: &Rc<FocusNode>,
    current: &Rc<FocusNode>,
    config: GroupConfig,
    cache: &mut GroupOrderCache,
    failure: &mut FocusClosePanic,
) -> Vec<Rc<FocusNode>> {
    let mut nodes = super::focus_scope::traversal_candidates(group);
    if !nodes.iter().any(|node| Rc::ptr_eq(node, current)) && belongs_to(current, group) {
        nodes.push(Rc::clone(current));
    }
    let snapshot = GroupOrderSnapshot::new(&nodes, group);
    if let Some((_, order)) = cache.iter().find(|(id, _)| *id == group.id()) {
        let mut ranks: FxHashMap<FocusNodeId, usize> =
            FxHashMap::with_capacity_and_hasher(order.len(), rustc_hash::FxBuildHasher);
        for (rank, &node_id) in order.iter().enumerate() {
            ranks.entry(node_id).or_insert(rank);
        }
        nodes.sort_short_by_key(|node| ranks.get(&node.id()).copied().unwrap_or(usize::MAX));
    } else {
        failure.run(|| config.policy.order(&mut nodes));
        snapshot.order(&mut nodes, cache, failure);
        cache.push((group.id(), nodes.iter().map(|node| node.id()).collect()));
    }
    snapshot.retire(failure);
    failure.retire(config.policy);
    nodes
}

enum Boundary {
    Group(Rc<FocusNode>, GroupConfig),
    Scope(Rc<FocusScopeNode>),
}

pub(super) fn linear_step(
    manager: &FocusManager,
    current: Option<&Rc<FocusNode>>,
    scope: &Rc<FocusScopeNode>,
    direction: TraversalDirection,
) -> ResolvedStep {
    let Some(current) = current else {
        // A scope that holds the focus with nothing in it to enter has no place in
        // the order around it, so the scope around it is entered as if anew.
        let transitions = manager.transitions();
        let origin = scope;
        let origin_node = origin.as_focus_node();
        let origin_generation = origin_node.attachment_generation();
        let mut failure = FocusClosePanic::for_rejection(origin_node.traversal_close_mode());
        let mut current_scope = Rc::clone(scope);
        let mut result = ResolvedStep::None;
        loop {
            if failure.preserving() {
                break;
            }
            let scope_node = current_scope.as_focus_node();
            let scope_id = scope_node.id();
            let scope_generation = scope_node.attachment_generation();
            let origin_valid = || {
                !manager.is_closed()
                    && manager.transitions() == transitions
                    && origin_node.is_attached()
                    && origin_node.attachment_generation() == origin_generation
                    && origin_node
                        .manager()
                        .is_some_and(|owner| std::ptr::eq(owner.as_ref(), manager))
                    && (origin_node.id() == scope_id
                        || origin_node
                            .ancestors()
                            .any(|parent| parent.id() == scope_id))
            };
            if !origin_valid()
                || !scope_node.is_attached()
                || !scope_node
                    .manager()
                    .is_some_and(|owner| std::ptr::eq(owner.as_ref(), manager))
            {
                break;
            }
            let step = failure
                .invoke(|| current_scope.step(None, direction))
                .unwrap_or_default();
            if failure.preserving()
                || !origin_valid()
                || !scope_node.is_attached()
                || scope_node.attachment_generation() != scope_generation
                || !scope_node
                    .manager()
                    .is_some_and(|owner| std::ptr::eq(owner.as_ref(), manager))
            {
                failure.retire(step);
                break;
            }
            if let ResolvedStep::Focus(target) = &step {
                if eligible(manager, target)
                    && target.ancestors().any(|parent| parent.id() == scope_id)
                {
                    result = step;
                } else {
                    failure.retire(step);
                }
                break;
            }
            let leaves = matches!(step, ResolvedStep::None)
                && current_scope.traversal_edge_behavior() == TraversalEdgeBehavior::ParentScope;
            match scope_node.enclosing_scope() {
                Some(around) if leaves => {
                    let previous = std::mem::replace(&mut current_scope, around);
                    failure.retire(previous);
                }
                _ => {
                    result = step;
                    break;
                }
            }
        }
        failure.retire(current_scope);
        return failure.finish_with(result);
    };
    let transitions = manager.transitions();
    let current_generation = current.attachment_generation();
    let had_primary_in_current = manager
        .primary_focus()
        .is_some_and(|focused| Rc::ptr_eq(&focused.traversal_unit(), current));
    if let Some(target) = current.traversal_override_target(direction)
        && !Rc::ptr_eq(current, &target)
        && eligible(manager, &target)
        && same_boundary(current, &target)
    {
        return ResolvedStep::Focus(target);
    }
    let boundaries: Vec<_> = current
        .ancestors()
        .filter_map(|node| {
            if let Some(scope) = node.as_scope() {
                Some(Boundary::Scope(scope))
            } else {
                node.traversal_group_snapshot()
                    .map(|config| Boundary::Group(node, config))
            }
        })
        .collect();
    let mut failure = FocusClosePanic::for_rejection(current.traversal_close_mode());
    let mut cache = Vec::new();
    let mut step = ResolvedStep::None;
    let mut selected_boundary = None;
    for boundary in &boundaries {
        if failure.preserving() {
            break;
        }
        step = match boundary {
            Boundary::Scope(scope) => failure
                .invoke(|| scope.resolve_traversal_with_cache(Some(current), direction, &mut cache))
                .unwrap_or_default(),
            Boundary::Group(group, config) => {
                let nodes = group_order(group, current, config.clone(), &mut cache, &mut failure);
                let index = nodes.iter().position(|node| Rc::ptr_eq(node, current));
                let group_id = group.id();
                let valid = |node: &Rc<FocusNode>| {
                    eligible(manager, node)
                        && node.ancestors().any(|parent| parent.id() == group_id)
                };
                let target =
                    match direction {
                        TraversalDirection::Forward => index
                            .and_then(|index| nodes[index + 1..].iter().find(|node| valid(node))),
                        TraversalDirection::Backward => index
                            .and_then(|index| nodes[..index].iter().rev().find(|node| valid(node))),
                    };
                let result = if let Some(target) = target {
                    ResolvedStep::Focus(Rc::clone(target))
                } else {
                    match config.edge {
                        TraversalEdgeBehavior::ClosedLoop => match direction {
                            TraversalDirection::Forward => nodes.iter().find(|node| valid(node)),
                            TraversalDirection::Backward => {
                                nodes.iter().rev().find(|node| valid(node))
                            }
                        }
                        .map_or(ResolvedStep::None, |node| {
                            ResolvedStep::Focus(Rc::clone(node))
                        }),
                        TraversalEdgeBehavior::Stop => ResolvedStep::None,
                        TraversalEdgeBehavior::LeaveView => ResolvedStep::Unfocus,
                        TraversalEdgeBehavior::ParentScope => ResolvedStep::RetryInParent,
                    }
                };
                for node in nodes {
                    failure.retire(node);
                }
                result
            }
        };
        if !matches!(step, ResolvedStep::RetryInParent) {
            selected_boundary = Some(match boundary {
                Boundary::Group(node, _) => node.id(),
                Boundary::Scope(scope) => scope.as_focus_node().id(),
            });
            break;
        }
    }
    for boundary in boundaries {
        match boundary {
            Boundary::Group(node, config) => {
                failure.retire(config.policy);
                failure.retire(node);
            }
            Boundary::Scope(scope) => failure.retire(scope),
        }
    }
    let step = failure.finish_with(step);
    // Discard the step if a policy callback moved focus, closed the manager,
    // detached or reparented `current` (or moved an ancestor out of
    // `selected_boundary`), or changed its traversal unit.
    if manager.transitions() != transitions
        || manager.is_closed()
        || !current.is_attached()
        || current.attachment_generation() != current_generation
        || !current
            .manager()
            .is_some_and(|owner| std::ptr::eq(owner.as_ref(), manager))
        || !Rc::ptr_eq(&current.traversal_unit(), current)
    {
        return ResolvedStep::None;
    }
    if !matches!(step, ResolvedStep::None)
        && !selected_boundary.is_some_and(|id| current.ancestors().any(|parent| parent.id() == id))
    {
        return ResolvedStep::None;
    }
    if had_primary_in_current
        && !manager
            .primary_focus()
            .is_some_and(|focused| Rc::ptr_eq(&focused.traversal_unit(), current))
    {
        return ResolvedStep::None;
    }
    if let ResolvedStep::Focus(target) = &step
        && (!eligible(manager, target)
            || !selected_boundary
                .is_some_and(|id| target.ancestors().any(|parent| parent.id() == id)))
    {
        return ResolvedStep::None;
    }
    step
}

#[derive(Clone, Copy)]
struct Geometry {
    primary_min: f64,
    primary_max: f64,
    secondary_min: f64,
    secondary_max: f64,
}

impl Geometry {
    fn from_rect(rect: Rect<f64>, direction: FocusDirection) -> Option<Self> {
        let (left, top, right, bottom) = (rect.left(), rect.top(), rect.right(), rect.bottom());
        if ![left, top, right, bottom]
            .iter()
            .all(|value| value.is_finite())
            || left >= right
            || top >= bottom
            || !(right - left).is_finite()
            || !(bottom - top).is_finite()
        {
            return None;
        }
        let (primary_min, primary_max, secondary_min, secondary_max) = match direction {
            FocusDirection::Right => (left, right, top, bottom),
            FocusDirection::Left => (-right, -left, top, bottom),
            FocusDirection::Down => (top, bottom, left, right),
            FocusDirection::Up => (-bottom, -top, left, right),
        };
        Some(Self {
            primary_min,
            primary_max,
            secondary_min,
            secondary_max,
        })
    }
    fn center(min: f64, max: f64) -> f64 {
        min + (max - min) * 0.5
    }
    fn primary_center(self) -> f64 {
        Self::center(self.primary_min, self.primary_max)
    }
    fn secondary_center(self) -> f64 {
        Self::center(self.secondary_min, self.secondary_max)
    }
    fn in_beam(self, other: Self) -> bool {
        self.secondary_min < other.secondary_max && other.secondary_min < self.secondary_max
    }
}

/// Compare nonnegative differences without overflowing finite endpoints.
#[derive(Clone, Copy)]
struct Distance {
    overflow: bool,
    value: f64,
}
impl Distance {
    fn between(a: f64, b: f64) -> Self {
        let value = (a - b).abs();
        if value.is_finite() {
            Self {
                overflow: false,
                value,
            }
        } else {
            Self {
                overflow: true,
                value: (a * 0.5 - b * 0.5).abs(),
            }
        }
    }
    fn cmp(self, other: Self) -> Ordering {
        self.overflow
            .cmp(&other.overflow)
            .then_with(|| self.value.total_cmp(&other.value))
    }
}

fn geometry(
    node: &Rc<FocusNode>,
    direction: FocusDirection,
    failure: &mut FocusClosePanic,
) -> Option<Geometry> {
    let (provider, fallback) = node.traversal_geometry_snapshot();
    let rect = if let Some(provider) = provider {
        let rect = if failure.preserving() {
            None
        } else {
            failure.invoke(|| provider.rect()).flatten()
        }
        .unwrap_or(fallback);
        failure.retire(provider);
        rect
    } else {
        fallback
    };
    Geometry::from_rect(rect, direction)
}

/// Cache the provider's result for this input, including unavailable geometry.
enum GeometrySnapshot {
    Unqueried,
    Sampled(Option<Geometry>),
}

struct SpatialCandidate {
    node: Rc<FocusNode>,
    geometry: GeometrySnapshot,
}

struct SpatialBoundary {
    node: Rc<FocusNode>,
    edge: TraversalEdgeBehavior,
}

struct SpatialSearch<'a> {
    manager: &'a FocusManager,
    current: &'a Rc<FocusNode>,
    source: Geometry,
    direction: FocusDirection,
}

fn spatial_target(
    search: &SpatialSearch<'_>,
    boundary: &Rc<FocusNode>,
    candidates: &mut [SpatialCandidate],
    wrap: bool,
    failure: &mut FocusClosePanic,
) -> Option<Rc<FocusNode>> {
    let mut best: Option<(Rc<FocusNode>, Geometry)> = None;
    for candidate in candidates {
        if Rc::ptr_eq(&candidate.node, search.current)
            || !eligible(search.manager, &candidate.node)
            || !belongs_to(&candidate.node, boundary)
        {
            continue;
        }
        let rect = match candidate.geometry {
            GeometrySnapshot::Unqueried => {
                let rect = geometry(&candidate.node, search.direction, failure);
                candidate.geometry = GeometrySnapshot::Sampled(rect);
                rect
            }
            GeometrySnapshot::Sampled(rect) => rect,
        };
        let Some(rect) = rect else {
            continue;
        };
        if !wrap && rect.primary_center() <= search.source.primary_center() {
            continue;
        }
        let better = best.as_ref().is_none_or(|(_, previous)| {
            let beam = previous
                .in_beam(search.source)
                .cmp(&rect.in_beam(search.source));
            let primary = if wrap {
                rect.primary_center().total_cmp(&previous.primary_center())
            } else {
                Distance::between(
                    rect.primary_min.max(search.source.primary_max),
                    search.source.primary_max,
                )
                .cmp(Distance::between(
                    previous.primary_min.max(search.source.primary_max),
                    search.source.primary_max,
                ))
            };
            let secondary =
                Distance::between(rect.secondary_center(), search.source.secondary_center()).cmp(
                    Distance::between(
                        previous.secondary_center(),
                        search.source.secondary_center(),
                    ),
                );
            beam.then(primary).then(secondary) == Ordering::Less
        });
        if better {
            best = Some((Rc::clone(&candidate.node), rect));
        }
    }
    best.map(|(node, _)| node)
}

/// What an arrow from `current` may land on below `root`, in tree order. A traversal unit is one
/// candidate, as for Tab: its descendants are reached through its entry. A unit `current` is in is
/// the reverse: its descendants are candidates and it is not, since its entry leads back inside.
fn spatial_candidates(
    root: &Rc<FocusNode>,
    current: &Rc<FocusNode>,
) -> SmallVec<[SpatialCandidate; 16]> {
    let mut candidates = SmallVec::new();
    let mut stack: Vec<_> = root.children().rev().collect();
    while let Some(node) = stack.pop() {
        let unit = node.is_traversal_unit();
        let inside = unit && (Rc::ptr_eq(&node, current) || belongs_to(current, &node));
        if !unit || inside {
            stack.extend(node.children().rev());
        }
        if !inside {
            candidates.push(SpatialCandidate {
                node,
                geometry: GeometrySnapshot::Unqueried,
            });
        }
    }
    candidates
}

pub(super) fn directional_step(
    manager: &FocusManager,
    current: &Rc<FocusNode>,
    direction: FocusDirection,
) -> ResolvedStep {
    let transitions = manager.transitions();
    let current_generation = current.attachment_generation();
    // Retain every backing node and freeze edges before a provider can replace
    // registrations, release the last external owner, or reparent a subtree.
    let mut scopes: SmallVec<[Rc<FocusScopeNode>; 8]> = SmallVec::new();
    let mut boundaries: SmallVec<[SpatialBoundary; 8]> = SmallVec::new();
    for node in current.ancestors() {
        if let Some(scope) = node.as_scope() {
            boundaries.push(SpatialBoundary {
                node,
                edge: scope.traversal_edge_behavior(),
            });
            scopes.push(scope);
        } else if let Some(edge) = node.traversal_group_edge() {
            boundaries.push(SpatialBoundary { node, edge });
        }
    }
    // Only boundaries up to the first non-`ParentScope` edge can ever be searched,
    // so collect candidates solely from that outermost reachable boundary rather
    // than materializing the entire root tree.
    let outermost_reachable = boundaries
        .iter()
        .position(|boundary| !matches!(boundary.edge, TraversalEdgeBehavior::ParentScope))
        .unwrap_or_else(|| boundaries.len().saturating_sub(1));
    let mut candidates = boundaries
        .get(outermost_reachable)
        .map_or_default(|boundary| spatial_candidates(&boundary.node, current));
    let mut failure = FocusClosePanic::for_rejection(current.traversal_close_mode());
    let source = geometry(current, direction, &mut failure);
    let mut step = ResolvedStep::None;
    let mut selected_boundary = None;
    if let Some(source) = source {
        let search = SpatialSearch {
            manager,
            current,
            source,
            direction,
        };
        for (index, boundary) in boundaries
            .iter()
            .enumerate()
            .take(outermost_reachable.saturating_add(1))
        {
            if failure.preserving() {
                break;
            }
            if let Some(target) = spatial_target(
                &search,
                &boundary.node,
                &mut candidates,
                false,
                &mut failure,
            ) {
                step = ResolvedStep::Focus(target);
                selected_boundary = Some(boundary.node.id());
                break;
            }
            match boundary.edge {
                TraversalEdgeBehavior::Stop => break,
                TraversalEdgeBehavior::LeaveView => {
                    step = ResolvedStep::Unfocus;
                    selected_boundary = Some(boundary.node.id());
                    break;
                }
                TraversalEdgeBehavior::ClosedLoop => {
                    if let Some(target) =
                        spatial_target(&search, &boundary.node, &mut candidates, true, &mut failure)
                    {
                        step = ResolvedStep::Focus(target);
                        selected_boundary = Some(boundary.node.id());
                    }
                    break;
                }
                TraversalEdgeBehavior::ParentScope if index + 1 == boundaries.len() => {
                    if let Some(target) =
                        spatial_target(&search, &boundary.node, &mut candidates, true, &mut failure)
                    {
                        step = ResolvedStep::Focus(target);
                        selected_boundary = Some(boundary.node.id());
                    }
                }
                TraversalEdgeBehavior::ParentScope => {}
            }
        }
    }
    for candidate in candidates {
        failure.retire(candidate.node);
    }
    for boundary in boundaries {
        failure.retire(boundary.node);
    }
    for scope in scopes {
        failure.retire(scope);
    }
    let step = failure.finish_with(step);
    // Discard the step if a provider moved focus, closed the manager, detached
    // or reparented `current`, or moved `current` out of `selected_boundary`.
    if manager.transitions() != transitions
        || manager.is_closed()
        || !current.is_attached()
        || current.attachment_generation() != current_generation
        || !current
            .manager()
            .is_some_and(|owner| std::ptr::eq(owner.as_ref(), manager))
        || !manager
            .primary_focus()
            .is_some_and(|focused| Rc::ptr_eq(&focused, current))
    {
        return ResolvedStep::None;
    }
    if !matches!(step, ResolvedStep::None)
        && !selected_boundary.is_some_and(|id| current.ancestors().any(|parent| parent.id() == id))
    {
        return ResolvedStep::None;
    }
    if let ResolvedStep::Focus(target) = &step
        && (!eligible(manager, target)
            || !selected_boundary
                .is_some_and(|id| target.ancestors().any(|parent| parent.id() == id)))
    {
        return ResolvedStep::None;
    }
    step
}
