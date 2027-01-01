//! Deriving a locator from an element (ADR-0497): the reverse of
//! [`locate_wire`](SemanticsOwner::locate_wire), for what was done by a handle and has to be done
//! again by a run whose handles are others.
//!
//! # What names an element
//!
//! The first of these that the element alone matches, in the tree a locator is resolved in:
//!
//! 1. what it is: its identifier, its role and name, its role and description, its role;
//! 2. what it is and a text under it (`has`): the list item with "Alice" in it.
//!
//! When neither is its own in the whole tree, the same under an ancestor that these rules name
//! (`within`): the "Delete" of that item. The fewest scopes win, then the nearest. When no ancestor
//! helps, the element's place (`nth`) among those like it in the nearest ancestor that has a name:
//! two unnamed buttons of one tool bar differ in nothing else the tree says.
//!
//! A value and a state never enter a locator, since a run changes them, nor does the text of a
//! container the tree shows only while it holds the focus. A window does not either: another run
//! numbers its own.
//!
//! # Cost
//!
//! One walk of the tree lists the entries by each criterion, in tree order. Every question after
//! that ("is it the only one under this ancestor") is a binary search over such a list, since a
//! subtree is a range of indices, and the climb ends at the first ancestor that holds another like
//! the element: every ancestor above holds it too.

use std::borrow::Cow;
use std::cell::RefCell;

use flui_protocol::{
    locator::DerivedLocator, locator::Locator, locator::Pick, locator::TextMatch, tree::ElementRef,
    wire::Role,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::outline::Outline;
use super::{NoTreeReason, Placement, WireFields, WireReadError, needs_the_focus, wire_role};
use crate::owner::SemanticsOwner;

/// The most scopes, one inside another, a locator is given: past them it reads worse than the
/// element's place, and says no more to whoever maintains the test.
const MAX_SCOPES: usize = 3;

/// How many of the texts under an element, from the top, are tried for one that names it.
const MAX_LABELS: usize = 64;

/// The longest text under an element that names it, in bytes: a label, not a paragraph.
const MAX_LABEL: usize = 80;

impl SemanticsOwner {
    /// A locator that `element` alone matches now, by the rules of ADR-0497 §2, with the revision
    /// of the tree it was derived on.
    ///
    /// # Errors
    ///
    /// [`WireReadError::NoTree`] before the first assembly, [`WireReadError::NotFound`] when the
    /// tree does not show `element`, [`WireReadError::Malformed`] when the published tree breaks
    /// AccessKit's contract.
    pub fn derive_locator_wire(
        &self,
        element: ElementRef,
        placement: Placement,
    ) -> Result<DerivedLocator, WireReadError> {
        let revision = self.revision();
        let element = element.element;
        self.with_published(|state, root_claims_focus| {
            let outline = Outline::new(self, state, root_claims_focus, placement);
            let index = outline.index_of(element)?;
            let locator = Index::of(&outline).locator(index);
            debug_assert_eq!(
                outline.named(&locator),
                [index],
                "BUG: {locator:?} was derived for one entry and resolves to others",
            );
            Some(DerivedLocator::new(locator, revision))
        })
        .map_err(|error| match error {
            NoTreeReason::NoTree => WireReadError::NoTree,
            NoTreeReason::Malformed => WireReadError::Malformed,
        })?
        .ok_or(WireReadError::NotFound { element })
    }
}

/// A criterion of an entry's own that a locator can start from.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Own<'s> {
    Identifier(&'s str),
    Named(Role, Cow<'s, str>),
    Described(Role, &'s str),
    Role(Role),
}

impl<'s> Own<'s> {
    /// The criteria the node of `fields` answers to, the one that names it best first.
    fn of(fields: WireFields<'_, 's>) -> impl Iterator<Item = Self> + use<'s> {
        let role = wire_role(fields.node.role());
        let named = fields.name().map(|name| Self::Named(role, name));
        let described = fields.description().map(|text| Self::Described(role, text));
        let own = [
            fields.identifier().map(Self::Identifier),
            named,
            described,
            Some(Self::Role(role)),
        ];
        own.into_iter().flatten()
    }

    /// The criterion that quotes the text the node of `fields` shows, when that is short enough to
    /// be a label: its name, or the description that carries the text of a role that may not be
    /// named.
    fn label(fields: WireFields<'_, 's>) -> Option<Self> {
        let role = wire_role(fields.node.role());
        let short = |text: &str| text.len() <= MAX_LABEL;
        if let Some(name) = fields.name() {
            return short(&name).then_some(Self::Named(role, name));
        }
        let text = fields.description()?;
        short(text).then_some(Self::Described(role, text))
    }

    fn locator(&self) -> Locator {
        match self {
            Self::Identifier(identifier) => Locator::identifier(*identifier),
            Self::Named(role, name) => Locator::role(*role).name(name.as_ref()),
            Self::Described(role, text) => {
                Locator::role(*role).description(TextMatch::exact(*text))
            }
            Self::Role(role) => Locator::role(*role),
        }
    }
}

/// The entries of an outline by what a locator can ask of them.
struct Index<'o, 's> {
    outline: &'o Outline<'s>,
    /// The entries that answer to each criterion, in tree order.
    matching: FxHashMap<Own<'s>, Vec<usize>>,
    /// The arguments [`Self::strict`] had no answer for so far: elements share their ancestors', and one
    /// that has a locator ends the search it was asked in.
    nameless: RefCell<FxHashSet<(usize, usize)>>,
}

impl<'o, 's> Index<'o, 's> {
    fn of(outline: &'o Outline<'s>) -> Self {
        let mut matching: FxHashMap<Own<'s>, Vec<usize>> = FxHashMap::default();
        for index in outline.indices() {
            for own in Own::of(outline.fields(outline.entry(index))) {
                matching.entry(own).or_default().push(index);
            }
        }
        Self {
            outline,
            matching,
            nameless: RefCell::default(),
        }
    }

    /// The locator that names entry `index`, and nothing else.
    fn locator(&self, index: usize) -> Locator {
        (0..=MAX_SCOPES)
            .find_map(|scopes| self.strict(index, scopes))
            .unwrap_or_else(|| self.nth(index))
    }

    /// The entries `own` matches, under `scope` when there is one.
    fn matches(&self, own: &Own<'s>, scope: Option<usize>) -> &[usize] {
        let all = self.matching.get(own).map_or(&[][..], Vec::as_slice);
        let Some(scope) = scope else {
            return all;
        };
        let under = self.outline.under(scope);
        let from = all.partition_point(|&index| index < under.start);
        let to = all.partition_point(|&index| index < under.end);
        &all[from..to]
    }

    /// A strict locator of entry `index` with `scopes` ancestors in it.
    fn strict(&self, index: usize, scopes: usize) -> Option<Locator> {
        if self.nameless.borrow().contains(&(index, scopes)) {
            return None;
        }
        let found = match scopes.checked_sub(1) {
            None if self.outline.parent(index).is_none() => Some(Locator::root()),
            None => self.by_itself(index, None),
            Some(outer) => self
                .outline
                .ancestors(index)
                .map_while(|scope| Some((scope, self.by_itself(index, Some(scope))?)))
                .filter(|&(scope, _)| self.stays(scope))
                .find_map(|(scope, locator)| Some(locator.within(self.strict(scope, outer)?))),
        };
        if found.is_none() {
            self.nameless.borrow_mut().insert((index, scopes));
        }
        found
    }

    /// The locator that only entry `index` matches under `scope`, or in the whole tree with none,
    /// by what the entry is or by what it holds.
    fn by_itself(&self, index: usize, scope: Option<usize>) -> Option<Locator> {
        let own = || Own::of(self.fields(index));
        own()
            .find(|own| self.matches(own, scope).len() == 1)
            .map(|own| own.locator())
            .or_else(|| own().find_map(|own| self.by_label(&own, index, scope)))
    }

    /// `own` with the first text under entry `index` that no other entry `own` matches under
    /// `scope` holds.
    fn by_label(&self, own: &Own<'s>, index: usize, scope: Option<usize>) -> Option<Locator> {
        let like_it = self.matches(own, scope);
        self.outline
            .under(index)
            .filter(|&inner| self.stays(inner))
            .filter_map(|inner| Own::label(self.fields(inner)))
            .take(MAX_LABELS)
            .find(|label| {
                let mut holders = self
                    .matches(label, scope)
                    .iter()
                    .flat_map(|&inner| self.outline.ancestors(inner))
                    .filter(|holder| like_it.binary_search(holder).is_ok());
                holders.all(|holder| holder == index)
            })
            .map(|label| own.locator().has(label.locator()))
    }

    /// The place of entry `index` among those its best criterion matches, in the nearest ancestor
    /// that can be named.
    fn nth(&self, index: usize) -> Locator {
        let own = Own::of(self.fields(index))
            .next()
            .expect("BUG: an entry always answers to its role");
        let scope = self
            .outline
            .ancestors(index)
            // The root holds everything: naming it says nothing.
            .filter(|&scope| self.outline.parent(scope).is_some())
            .filter(|&scope| self.stays(scope))
            .find_map(|scope| {
                let named = (0..MAX_SCOPES).find_map(|scopes| self.strict(scope, scopes))?;
                Some((scope, named))
            });
        let (scope, locator) = match scope {
            Some((scope, named)) => (Some(scope), own.locator().within(named)),
            None => (None, own.locator()),
        };
        let before = self
            .matches(&own, scope)
            .partition_point(|&other| other < index);
        locator.pick(Pick::Nth(u32::try_from(before).unwrap_or(u32::MAX)))
    }

    fn fields(&self, index: usize) -> WireFields<'_, 's> {
        self.outline.fields(self.outline.entry(index))
    }

    /// Whether the tree shows entry `index` wherever the focus is, so that a locator may lean on it.
    fn stays(&self, index: usize) -> bool {
        !needs_the_focus(&self.outline.entry(index).node)
    }
}
