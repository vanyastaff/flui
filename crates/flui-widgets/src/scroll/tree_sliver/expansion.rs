//! Which of a tree's nodes are expanded: the one place a node's expansion is decided.
//!
//! A node starts as its source says ([`TreeNodeSource::is_initially_expanded`]), asked when the
//! node first gets a row. From then on the tree keeps what was decided for it, by that answer or
//! by a command: every expanded node, and each collapsed node that would start expanded, so a
//! node the application collapsed does not reopen. A collapsed node that starts collapsed is not
//! kept, which bounds the set by the nodes that are or would be expanded.
//!
//! A change runs the node's `Hash`, `Eq` and `Clone` before it changes anything, and a node it
//! lets go of is [kept](RetiredModelValues::keep) for release after the model's borrow, so a panic
//! in any of the three leaves the set as it was and drops no node.
//!
//! [`TreeNodeSource::is_initially_expanded`]: super::TreeNodeSource::is_initially_expanded

use std::hash::{BuildHasher, Hash, RandomState};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::retired::RetiredModelValues;

/// The nodes a decision is kept for, and the decision: `true` for expanded.
pub(super) struct Expansion<N> {
    /// Hashes the application's nodes: seeded, since the nodes are the application's content.
    hasher: RandomState,
    /// The decided nodes by their hash.
    decided: FxHashMap<u64, SmallVec<[(N, bool); 1]>>,
}

impl<N: Clone + Eq + Hash + 'static> Expansion<N> {
    /// No node decided.
    pub(super) fn new() -> Self {
        Self {
            hasher: RandomState::new(),
            decided: FxHashMap::default(),
        }
    }

    /// What was decided for `node`, or `None` when it is as its source says it starts.
    pub(super) fn decided(&self, node: &N) -> Option<bool> {
        let hash = self.hasher.hash_one(node);
        self.decided
            .get(&hash)?
            .iter()
            .find(|(decided, _)| decided == node)
            .map(|&(_, expanded)| expanded)
    }

    /// Whether `node` is expanded. A node nothing was decided for is not: it is asked how it
    /// starts when it gets a row.
    pub(super) fn is_expanded(&self, node: &N) -> bool {
        self.decided(node) == Some(true)
    }

    /// Decides `node`: expanded, or collapsed. A collapse is kept only for a node that
    /// `starts_expanded`.
    pub(super) fn decide(
        &mut self,
        node: &N,
        expanded: bool,
        starts_expanded: bool,
        retired_model_values: &RetiredModelValues,
    ) {
        let hash = self.hasher.hash_one(node);
        let at = self
            .decided
            .get(&hash)
            .and_then(|bucket| bucket.iter().position(|(decided, _)| decided == node));
        let keep = expanded || starts_expanded;
        match (at, keep) {
            (Some(at), true) => {
                if let Some(bucket) = self.decided.get_mut(&hash) {
                    bucket[at].1 = expanded;
                }
            }
            (Some(at), false) => {
                if let Some(bucket) = self.decided.get_mut(&hash) {
                    retired_model_values.keep(bucket.swap_remove(at));
                    if bucket.is_empty() {
                        self.decided.remove(&hash);
                    }
                }
            }
            (None, true) => {
                let kept = node.clone();
                self.decided.entry(hash).or_default().push((kept, expanded));
            }
            (None, false) => {}
        }
    }

    /// A copy of the decisions as they are, for the rows a build hands out. A node's `Clone`
    /// that panics leaves the nodes copied so far kept by `retired_model_values`.
    pub(super) fn snapshot(&self, retired_model_values: &RetiredModelValues) -> Self {
        let mut copy =
            retired_model_values.hold(FxHashMap::<u64, SmallVec<[(N, bool); 1]>>::default());
        for (&hash, bucket) in &self.decided {
            for (node, expanded) in bucket {
                let kept = node.clone();
                copy.entry(hash).or_default().push((kept, *expanded));
            }
        }
        Self {
            hasher: self.hasher.clone(),
            decided: copy.take(),
        }
    }
}
