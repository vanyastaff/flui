//! Locating elements (ADR-0238 §4, R6, R7): a [`Locator`](flui_protocol::locator::Locator) resolved over the
//! published tree.
//!
//! A locator describes elements; it is resolved afresh at every use against
//! the tree as the adapter would read it, so it cannot act on a node that has
//! since been replaced. The criteria read the same wire [`Node`](flui_protocol::tree::Node) an agent gets
//! from `window.snapshot`, so a locator matches exactly what the outline shows.
//!
//! # Scope
//!
//! `within` and `has` are evaluated over the filtered tree: an ancestor or a
//! descendant is a node that tree shows, so an unlabelled container the
//! adapters lift away is not a scope. The scoping locators' own `pick` is
//! ignored: a scope is every element they describe.
//!
//! # Strictness
//!
//! [`SemanticsOwner::locate_wire`] lists what a locator matches, so a caller
//! can see what is ambiguous; `first`, `last` and `nth` narrow the list to the
//! one match they name. Where one element is needed, a strict locator's list,
//! read with `max_matches` of [`flui_protocol::locator::STRICT_CANDIDATES`],
//! goes to [`flui_protocol::locator::resolve_strict`], the one strict-locator
//! rule.

use flui_protocol::{locator::LocateParams, locator::Match, locator::Matches, tree::ElementRef};

use super::outline::Outline;
use super::{NoTreeReason, Placement, WireReadError};
use crate::owner::SemanticsOwner;

/// Why the published tree could not be searched for a locator's matches.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WireLocateError {
    /// No semantics tree has been assembled yet.
    #[error("no semantics tree has been assembled yet")]
    NoTree,
    /// The published tree could not be read.
    #[error("the published semantics tree is malformed")]
    Malformed,
}

impl From<WireReadError> for WireLocateError {
    fn from(error: WireReadError) -> Self {
        match error {
            WireReadError::NoTree => Self::NoTree,
            // A locate never scopes a read, so `NotFound` cannot arise; the
            // tree itself is what is wrong.
            _ => Self::Malformed,
        }
    }
}

impl SemanticsOwner {
    /// The elements `params.locator` matches now, in tree order, each with the
    /// revision it was read on.
    ///
    /// A strict locator lists every match; `first`, `last` and `nth` list the
    /// one they name, or none. No match is an empty list, not an error: a wait
    /// for an element to appear polls this. `max_matches` keeps the first
    /// matches and counts the rest in `omitted`.
    ///
    /// # Errors
    ///
    /// [`WireLocateError::NoTree`] before the first assembly,
    /// [`WireLocateError::Malformed`] when the published tree breaks
    /// AccessKit's contract.
    pub fn locate_wire(
        &self,
        params: &LocateParams,
        placement: Placement,
    ) -> Result<Matches, WireLocateError> {
        let revision = self.revision();
        let located = self.with_published(|state, root_claims_focus| {
            let outline = Outline::new(self, state, root_claims_focus, placement);
            let mut named = outline.named(&params.locator);
            let mut omitted = 0;
            if let Some(max) = params.max_matches {
                let max = usize::try_from(max).unwrap_or(usize::MAX);
                if named.len() > max {
                    omitted = u32::try_from(named.len() - max).unwrap_or(u32::MAX);
                    named.truncate(max);
                }
            }
            let matches = named
                .into_iter()
                .map(|index| {
                    let element = ElementRef::new(placement.window, outline.entry(index).id);
                    Match::new(element, revision, outline.wire(index))
                })
                .collect();
            let mut out = Matches::new(matches);
            out.omitted = omitted;
            out
        });
        located.map_err(published_error)
    }
}

fn published_error(error: NoTreeReason) -> WireLocateError {
    match error {
        NoTreeReason::NoTree => WireLocateError::NoTree,
        NoTreeReason::Malformed => WireLocateError::Malformed,
    }
}
