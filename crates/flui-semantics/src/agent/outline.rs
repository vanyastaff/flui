//! The published tree in document order, as an agent's filter shows it: what a [`Locator`] is
//! searched in.
//!
//! An entry is the published node itself, so searching a window copies nothing: a criterion reads
//! the one field it compares, and only a match is written out as a wire [`Node`].

use std::borrow::Cow;
use std::ops::Range;

use accesskit_consumer::{FilterResult, NodeRef, TreeState};
use flui_protocol::{
    locator::Locator, locator::Pick, locator::StateFilter, locator::TextMatch, tree::ElementId,
    tree::Node,
};

use super::{
    AgentFilter, Placement, WireFields, element_id, logical_bounds, surface_rect, wire_node,
    wire_role,
};
use crate::owner::SemanticsOwner;

/// One node of the filtered tree.
pub(super) struct Entry<'s> {
    pub(super) node: NodeRef<'s>,
    pub(super) id: ElementId,
    /// Itself or an ancestor the tree shows is disabled.
    disabled: bool,
    parent: Option<usize>,
    /// The last index of this node's subtree.
    end: usize,
}

/// The filtered tree in document order, so a subtree is a range of indices.
pub(super) struct Outline<'s> {
    entries: Vec<Entry<'s>>,
    root_claims_focus: bool,
    /// The ratio the owner scales its published root by.
    published_ratio: f64,
    placement: Placement,
}

impl<'s> Outline<'s> {
    /// The tree of `owner`, published as `state`.
    pub(super) fn new(
        owner: &SemanticsOwner,
        state: &'s TreeState,
        root_claims_focus: bool,
        placement: Placement,
    ) -> Self {
        let filter = AgentFilter::of(owner);
        let root = state.root();
        let mut entries: Vec<Entry<'s>> = Vec::new();
        // Each node with what the filter answered it, and the nearest one above it in the outline.
        let mut open = vec![(root, filter.apply(&root), None)];
        while let Some((node, kept, parent)) = open.pop() {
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
                    .map(|child| (child, filter.apply_under(&child, kept), above))
                    .filter(|(_, kept, _)| *kept != FilterResult::ExcludeSubtree),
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

    /// Whether `entry` meets each of `locator`'s own criteria (not its scoping), those that read
    /// a word of the node before those that read its text.
    fn describes(&self, locator: &Locator, entry: &Entry<'_>) -> bool {
        let fields = self.fields(entry);
        let StateFilter {
            checked,
            disabled,
            focused,
            expanded,
            selected,
            ..
        } = locator.state;
        (!locator.root || entry.parent.is_none())
            && locator
                .role
                .is_none_or(|role| role == wire_role(entry.node.role()))
            && locator
                .identifier
                .as_deref()
                .is_none_or(|identifier| fields.identifier() == Some(identifier))
            && disabled.is_none_or(|disabled| disabled == entry.disabled)
            && focused.is_none_or(|focused| focused == fields.focused())
            && (checked.is_none() || checked == fields.checked())
            && (expanded.is_none() || expanded == fields.expanded())
            && (selected.is_none() || selected == fields.selected())
            && reads(locator.name.as_ref(), || fields.name())
            && reads(locator.value.as_ref(), || fields.value())
            && reads(locator.description.as_ref(), || {
                fields.description().map(Cow::Borrowed)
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
        let mut wire = wire_node(&entry.node, entry.id, self.root_claims_focus);
        wire.surface_rect = logical_bounds(&entry.node, self.published_ratio)
            .map(|logical| surface_rect(logical, self.placement));
        if entry.node.is_root() {
            wire.window = Some(self.placement.window);
        }
        wire
    }
}

/// Whether the node has the text `criterion` asks for, when it asks for any.
fn reads<'t>(criterion: Option<&TextMatch>, text: impl FnOnce() -> Option<Cow<'t, str>>) -> bool {
    criterion.is_none_or(|criterion| text().is_some_and(|text| criterion.matches(&text)))
}
