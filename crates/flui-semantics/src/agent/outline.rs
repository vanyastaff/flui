//! The published tree in document order, as an agent's filter shows it: what a [`Locator`] is
//! searched in.
//!
//! An entry is the published node itself, so searching a window copies nothing: a criterion reads
//! the one field it compares, and only a match is written out as a wire [`Node`].

use std::borrow::Cow;
use std::ops::Range;

use accesskit_consumer::{FilterResult, NodeRef, TreeState};
use flui_protocol::locator::{Locator, LocatorSubject, Pick};
use flui_protocol::tree::{ElementId, Node};
use flui_protocol::wire::{CheckedState, Role};

use super::{
    AgentFilter, Placement, WireFields, element_id, logical_bounds, surface_rect, wire_node_in,
    wire_role,
};
use crate::owner::SemanticsOwner;

/// One node of the filtered tree.
pub(super) struct Entry<'s> {
    pub(super) node: NodeRef<'s>,
    pub(super) id: ElementId,
    /// Itself or an ancestor the tree shows is disabled.
    pub(super) disabled: bool,
    /// Neither this node nor any ancestor carries `data().is_hidden()`.
    clean: bool,
    parent: Option<usize>,
    /// The last index of this node's subtree.
    end: usize,
}

/// The filtered tree in document order, so a subtree is a range of indices.
pub(super) struct Outline<'s> {
    owner: &'s SemanticsOwner,
    entries: Vec<Entry<'s>>,
    root_claims_focus: bool,
    /// The ratio the owner scales its published root by.
    published_ratio: f64,
    placement: Placement,
}

impl<'s> Outline<'s> {
    /// The tree of `owner`, published as `state`.
    pub(super) fn new(
        owner: &'s SemanticsOwner,
        state: &'s TreeState,
        root_claims_focus: bool,
        placement: Placement,
    ) -> Self {
        let filter = AgentFilter::of(owner);
        let root = state.root();
        let mut entries: Vec<Entry<'s>> = Vec::new();
        // Each node with what the filter answered it, the nearest one above it
        // in the outline, and whether neither it nor any ancestor carries `data().is_hidden()`.
        let root_clean = !root.data().is_hidden();
        let mut open = vec![(root, filter.apply_in(&root, root_clean), None, root_clean)];
        while let Some((node, kept, parent, clean)) = open.pop() {
            // The root is shown whatever the filter says of it.
            let shown = kept == FilterResult::Include || node.is_root();
            let above = match element_id(&node) {
                Some(id) if shown => {
                    let index = entries.len();
                    let disabled = node.is_disabled()
                        || parent.is_some_and(|parent: usize| entries[parent].disabled);
                    entries.push(Entry {
                        node,
                        id,
                        disabled,
                        clean,
                        parent,
                        end: index,
                    });
                    Some(index)
                }
                // A node with no id shows nothing below it.
                None if shown => continue,
                _ => parent,
            };
            open.extend(
                node.children()
                    .rev()
                    .map(|child| {
                        let child_kept = filter.apply_under(&child, kept, clean);
                        let child_clean = clean && !child.data().is_hidden();
                        (child, child_kept, above, child_clean)
                    })
                    .filter(|(_, kept, _, _)| *kept != FilterResult::ExcludeSubtree),
            );
        }
        // A subtree ends at its last descendant: children are visited after
        // their parent, so walking back folds each end into its parent's.
        for index in (1..entries.len()).rev() {
            if let Some(parent) = entries[index].parent {
                entries[parent].end = entries[parent].end.max(entries[index].end);
            }
        }
        Self {
            owner,
            entries,
            root_claims_focus,
            published_ratio: owner.device_pixel_ratio(),
            placement,
        }
    }

    /// The entries, by their place in tree order.
    pub(super) fn indices(&self) -> Range<usize> {
        0..self.entries.len()
    }

    /// The entry `element` names, when the tree shows it.
    pub(super) fn index_of(&self, element: ElementId) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == element)
    }

    pub(super) fn entry(&self, index: usize) -> &Entry<'s> {
        &self.entries[index]
    }

    pub(super) fn parent(&self, index: usize) -> Option<usize> {
        self.entries[index].parent
    }

    /// The entries above entry `index`, the nearest first.
    pub(super) fn ancestors(&self, index: usize) -> impl Iterator<Item = usize> {
        std::iter::successors(self.parent(index), |&above| self.parent(above))
    }

    /// The entries under entry `index`.
    pub(super) fn under(&self, index: usize) -> Range<usize> {
        index + 1..self.entries[index].end + 1
    }

    /// The entries `locator` names, in tree order: every one it describes, or the one its `pick`
    /// takes of them.
    pub(super) fn named(&self, locator: &Locator) -> Vec<usize> {
        let mut described = self
            .evaluate(locator)
            .into_iter()
            .enumerate()
            .filter_map(|(index, holds)| holds.then_some(index));
        let one = |index: Option<usize>| index.into_iter().collect();
        match locator.pick {
            Pick::First => one(described.next()),
            Pick::Last => one(described.next_back()),
            Pick::Nth(n) => one(usize::try_from(n).ok().and_then(|n| described.nth(n))),
            // Strict, and any pick a later schema adds, lists every match.
            _ => described.collect(),
        }
    }

    /// Which entries satisfy `locator`, ignoring its `pick`.
    fn evaluate(&self, locator: &Locator) -> Vec<bool> {
        let count = self.entries.len();
        if locator
            .window
            .is_some_and(|window| window != self.placement.window)
        {
            return vec![false; count];
        }
        let mut holds: Vec<bool> = self
            .entries
            .iter()
            .map(|entry| self.describes(locator, entry))
            .collect();
        if let Some(scope) = &locator.within {
            let scopes = self.evaluate(scope);
            let mut under = vec![false; count];
            for (index, entry) in self.entries.iter().enumerate() {
                if let Some(parent) = entry.parent {
                    under[index] = scopes[parent] || under[parent];
                }
                holds[index] &= under[index];
            }
        }
        if let Some(inner) = &locator.has {
            // Matches in a subtree, from running totals: the subtree of
            // `index` is the range after it up to its `end`.
            let inner = self.evaluate(inner);
            let mut seen = Vec::with_capacity(count + 1);
            seen.push(0_usize);
            for &holds_inner in &inner {
                seen.push(seen[seen.len() - 1] + usize::from(holds_inner));
            }
            for (index, entry) in self.entries.iter().enumerate() {
                holds[index] &= seen[entry.end + 1] - seen[index + 1] > 0;
            }
        }
        holds
    }

    /// Whether `entry` meets each of `locator`'s own criteria, not its scoping.
    fn describes(&self, locator: &Locator, entry: &Entry<'_>) -> bool {
        (!locator.root || entry.parent.is_none())
            && locator.describes(&OutlineEntry {
                fields: self.fields(entry),
                disabled: entry.disabled,
            })
    }

    pub(super) fn fields<'e>(&self, entry: &'e Entry<'s>) -> WireFields<'e, 's> {
        WireFields {
            node: &entry.node,
            root_claims_focus: self.root_claims_focus,
        }
    }

    /// The entry at `index` as the wire writes it, with no children.
    pub(super) fn wire(&self, index: usize) -> Node {
        let entry = &self.entries[index];
        let mut wire = self.owner.with_forms(wire_node_in(
            &entry.node,
            entry.id,
            self.root_claims_focus,
            entry.clean,
        ));
        wire.surface_rect = logical_bounds(&entry.node, self.published_ratio)
            .map(|logical| surface_rect(logical, self.placement));
        if entry.node.is_root() {
            wire.window = Some(self.placement.window);
        }
        wire
    }
}

/// An entry as a locator asks of it: each field is read off the published node when it is compared.
struct OutlineEntry<'e, 's> {
    fields: WireFields<'e, 's>,
    /// Itself or an ancestor the tree shows.
    disabled: bool,
}

impl LocatorSubject for OutlineEntry<'_, '_> {
    fn role(&self) -> Role {
        wire_role(self.fields.node.role())
    }

    fn name(&self) -> Option<Cow<'_, str>> {
        self.fields.name()
    }

    fn value(&self) -> Option<Cow<'_, str>> {
        self.fields.value()
    }

    fn description(&self) -> Option<Cow<'_, str>> {
        self.fields.description().map(Cow::Borrowed)
    }

    fn identifier(&self) -> Option<&str> {
        self.fields.identifier()
    }

    fn checked(&self) -> Option<CheckedState> {
        self.fields.checked()
    }

    fn disabled(&self) -> bool {
        self.disabled
    }

    fn focused(&self) -> bool {
        self.fields.focused()
    }

    fn expanded(&self) -> Option<bool> {
        self.fields.expanded()
    }

    fn selected(&self) -> Option<bool> {
        self.fields.selected()
    }
}
