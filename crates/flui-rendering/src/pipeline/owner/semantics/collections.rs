//! Reconciliation of the sets and tables the built semantics tree declares: positions and sizes
//! are published only where the tree keeps their collection.

use std::num::NonZeroUsize;
use std::rc::Rc;

use flui_foundation::RenderId;
use flui_semantics::{
    AccessibilityNodeId, SemanticsCollectionOrigin, SemanticsConfiguration, SemanticsIndexOrigin,
    SetSize, TableShape,
};
use rustc_hash::FxHashMap;

use super::super::subtree_arena::ensure_stack;
use super::{
    AssembledSemantics, AssembledTree, BuiltSemanticsNode, SemanticsChild, regions::SemanticsSource,
};

/// A set as a member below it is held to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DeclaredSet {
    /// The render node that declared it; a region declares sets of its own.
    host: Option<RenderId>,
    size: SetSize,
    origin: SemanticsCollectionOrigin,
}

/// A set an ancestor in the built tree contains.
#[derive(Clone, Copy)]
struct SetScope {
    set: DeclaredSet,
    /// A member below would read this set's total as its own: withhold it.
    omit_total: bool,
}

/// The nearest set and table above a node: all that what it and the nodes below it publish of
/// their places takes from above.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct NearestCollections {
    set: Option<DeclaredSet>,
    table: Option<TableShape>,
}

/// What a subtree with a place, a set or a table in it has to do with the collections above it.
#[derive(Debug, Clone)]
pub(super) struct Membership {
    /// The ones its places were held to, if there were any.
    nearest: Option<Rc<NearestCollections>>,
    /// A member in it belongs to none of the sets above, so their totals are withheld.
    withholds: bool,
}

impl Membership {
    fn found(&self) -> SubtreeFindings {
        SubtreeFindings {
            any: true,
            withholds: self.withholds,
        }
    }
}

/// A kept subtree now stands under another set or table than its places were held to.
#[derive(Debug)]
pub(super) struct CollectionsChanged;

/// Holds every place a node declares to the sets and tables it actually sits
/// in once the tree is built, so a node the clip dropped imposes no scope.
///
/// AccessKit pairs a position with the size of the nearest included ancestor
/// that declares one (`size_of_set_from_container`) and a cell with the
/// nearest table. So:
///
/// - a position past its own known set's size is not published ("item 8 of
///   3"), nor a cell or row outside its known table ("row 5 of 3");
/// - a member of an unknown or separately authored set must not
///   acquire an unrelated total through that walk ("item 12 of 5"): the totals
///   of the known sets above it are withheld rather than a sentinel invented.
///
/// A kept subtree was held to its scopes when it was formed, so it needs the same ones now; the
/// totals it withheld then, it withholds again. A node in place stands under the scopes it stood
/// under, and those publish what they did, so it must have the same to do with them.
/// `memberships` receives that of each node with something to hold, for the record of it.
pub(super) fn reconcile_collections(
    assembled: &mut AssembledSemantics<'_>,
    memberships: &mut FxHashMap<AccessibilityNodeId, Membership>,
) -> Result<(), CollectionsChanged> {
    let mut reconciliation = Reconciliation {
        sets: smallvec::SmallVec::new(),
        memberships,
    };
    for placed in &mut assembled.in_place {
        let nearest = placed
            .membership
            .as_ref()
            .and_then(|membership| membership.nearest.clone());
        let had = placed.membership.as_ref().map_or_default(Membership::found);
        if reconciliation.visit(&mut placed.node, nearest.as_ref())? != had {
            return Err(CollectionsChanged);
        }
    }
    if let AssembledTree::New(Some(root)) = &mut assembled.tree {
        reconciliation.visit(root, None)?;
    }
    Ok(())
}

/// What the nodes above one learn from its subtree.
#[derive(Clone, Copy, Default, PartialEq)]
struct SubtreeFindings {
    /// Something in it has a place, or is a set or a table.
    any: bool,
    /// A member in it belongs to none of the sets above it.
    withholds: bool,
}

struct Reconciliation<'a> {
    sets: smallvec::SmallVec<[SetScope; 8]>,
    memberships: &'a mut FxHashMap<AccessibilityNodeId, Membership>,
}

impl Reconciliation<'_> {
    fn visit(
        &mut self,
        node: &mut BuiltSemanticsNode<'_>,
        nearest: Option<&Rc<NearestCollections>>,
    ) -> Result<SubtreeFindings, CollectionsChanged> {
        ensure_stack(|| {
            let above = nearest.map_or_default(|nearest| **nearest);
            // A position is held to its own set's size only: a node that
            // carries its own set size (such as a tree item carrying its
            // sibling count) is held to that size and does not read an
            // ancestor's total; otherwise a position numbered for another set
            // withholds the ancestor's total below.
            let own_set_size = node.config.size_of_set();
            let is_member = own_set_size.is_none() && node.config.position_in_set().is_some();
            let member_of_nearest =
                is_member && member_matches(node.config.index_origin(), above.set.as_ref());
            let effective_size = own_set_size
                .or_else(|| above.set.filter(|_| member_of_nearest).map(|set| set.size));
            let mut found = SubtreeFindings {
                any: has_place(&node.config),
                withholds: is_member && !member_of_nearest,
            };
            hold_places_to_scopes(&mut node.config, effective_size, above.table);
            // Only a member that would read an unrelated total withholds it:
            // an unknown set with no positioned member below leaves the totals
            // above it alone, and one with members reaches here through them.
            if found.withholds {
                self.withhold_totals();
            }
            let own_set = node
                .config
                .position_in_set()
                .is_none()
                .then_some(own_set_size)
                .flatten()
                .map(|size| DeclaredSet {
                    host: match node.source {
                        SemanticsSource::Render(id) => Some(id),
                        SemanticsSource::Region(_) => None,
                    },
                    size,
                    origin: node
                        .config
                        .collection_origin()
                        .unwrap_or(SemanticsCollectionOrigin::Authored),
                });
            // A table, a grid or a tree grid is its cells' table whether or
            // not it declares a shape: without one its extent is unbounded,
            // and an outer table's shape does not bound its cells.
            let own_table = node.config.published_table_shape().or_else(|| {
                matches!(
                    node.config.role(),
                    flui_semantics::SemanticsRole::Table
                        | flui_semantics::SemanticsRole::Grid
                        | flui_semantics::SemanticsRole::TreeGrid
                )
                .then(|| TableShape::new(SetSize::Unknown, SetSize::Unknown))
            });
            found.any |= own_table.is_some();
            let own_nearest = (own_set.is_some() || own_table.is_some()).then(|| {
                Rc::new(NearestCollections {
                    set: own_set.or(above.set),
                    table: own_table.or(above.table),
                })
            });
            if let Some(set) = own_set {
                self.sets.push(SetScope {
                    set,
                    omit_total: false,
                });
            }
            for child in &mut node.children {
                let below = own_nearest.as_ref().or(nearest);
                let in_child = match child {
                    SemanticsChild::Built(built) => self.visit(built, below)?,
                    SemanticsChild::Kept(kept) => {
                        self.repeat(kept.facts.membership.as_ref(), below)?
                    }
                    // None of its nodes has a place.
                    SemanticsChild::Run(_) => continue,
                };
                found.any |= in_child.any;
                found.withholds |= in_child.withholds;
            }
            if own_set.is_some()
                && self
                    .sets
                    .pop()
                    .expect("BUG: the scope pushed for this node is on top")
                    .omit_total
            {
                node.config.omit_collection_total();
            }
            if found.any
                && let SemanticsSource::Render(id) = node.source
            {
                self.memberships.insert(
                    AccessibilityNodeId::from(id),
                    Membership {
                        nearest: nearest.cloned(),
                        withholds: found.withholds,
                    },
                );
            }
            Ok(found)
        })
    }

    /// Does for a kept subtree what the visit that formed it did, when it stands under the same
    /// collections.
    fn repeat(
        &mut self,
        membership: Option<&Membership>,
        nearest: Option<&Rc<NearestCollections>>,
    ) -> Result<SubtreeFindings, CollectionsChanged> {
        let Some(membership) = membership else {
            return Ok(SubtreeFindings::default());
        };
        if membership.nearest.as_ref() != nearest {
            return Err(CollectionsChanged);
        }
        if membership.withholds {
            self.withhold_totals();
        }
        Ok(membership.found())
    }

    /// Withholds the total of every known set above the node visited.
    fn withhold_totals(&mut self) {
        for scope in &mut self.sets {
            scope.omit_total |= matches!(scope.set.size, SetSize::Known(_));
        }
    }
}

/// Whether `config` declares a place in a set or a table, or a set or a table for others.
fn has_place(config: &SemanticsConfiguration) -> bool {
    config.size_of_set().is_some()
        || config.position_in_set().is_some()
        || config.cell_position().is_some()
        || config.row_index().is_some()
}

/// Whether a member's position belongs to the nearest set above it: a lazy
/// host's stamp to that host, an authored position to an authored set.
fn member_matches(origin: Option<SemanticsIndexOrigin>, nearest: Option<&DeclaredSet>) -> bool {
    let Some(set) = nearest.filter(|set| matches!(set.size, SetSize::Known(_))) else {
        return false;
    };
    match origin {
        Some(SemanticsIndexOrigin::Collection(host)) => set.host == Some(host),
        Some(SemanticsIndexOrigin::Authored) | None => {
            set.origin == SemanticsCollectionOrigin::Authored
        }
    }
}

/// Clear the places `config` declares that its nearest set and table cannot
/// hold. Assembly re-runs on every mark, so a drop is logged at debug level
/// only, where a warning would repeat.
fn hold_places_to_scopes(
    config: &mut SemanticsConfiguration,
    set_size: Option<SetSize>,
    table: Option<TableShape>,
) {
    if let Some(index) = config.position_in_set()
        && let Some(SetSize::Known(size)) = set_size
        && index >= size
    {
        tracing::debug!(
            index,
            size,
            "a semantics position is past its set's size; not published"
        );
        config.clear_position_in_set();
    }
    if let Some(cell) = config.cell_position()
        && !cell_fits(cell, table)
    {
        tracing::debug!(
            ?cell,
            ?table,
            "a semantics cell does not lie inside its table; not published"
        );
        config.clear_cell_position();
    }
    if let Some(row) = config.row_index()
        && !row_fits(row, table)
    {
        tracing::debug!(
            row = row.get(),
            ?table,
            "a semantics row is not one of its table's; not published"
        );
        config.clear_row_index();
    }
}

/// Whether a cell, with its spans, lies inside the table it sits in. A known
/// extent bounds it; an unknown one cannot be exceeded.
fn cell_fits(cell: flui_semantics::CellPosition, table: Option<TableShape>) -> bool {
    let within = |first: NonZeroUsize, span: NonZeroUsize, extent: SetSize| match extent {
        SetSize::Known(count) => first
            .get()
            .checked_add(span.get() - 1)
            .is_some_and(|last| last <= count),
        _ => true,
    };
    table.is_none_or(|table| {
        within(cell.row(), cell.row_span(), table.rows())
            && within(cell.column(), cell.column_span(), table.columns())
    })
}

/// Whether a row is one of the rows of the table it sits in.
fn row_fits(row: NonZeroUsize, table: Option<TableShape>) -> bool {
    table.is_none_or(|table| match table.rows() {
        SetSize::Known(count) => row.get() <= count,
        _ => true,
    })
}
