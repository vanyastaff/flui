//! What held what in the work of some segments, the same work in the same place told once.

use rustc_hash::FxHashMap;

use flui_protocol::timeline::WorkKind;

use super::Segment;
use super::breakdown::{Key, Longest, key, places};

/// The work of some segments as a tree: under a piece of work stands what it held. The pieces of one
/// kind and subject that stand in the same place, in one segment or in several, are one node.
///
/// The whole of a segment is no node, so what stands in it alone is a root.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CallTree {
    nodes: Vec<CallNode>,
    roots: Vec<usize>,
}

/// One node of a [`CallTree`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CallNode {
    /// What was timed.
    pub kind: WorkKind,
    /// What it was about: the number [`TimeLine::subject`](super::TimeLine::subject) takes.
    pub subject: u64,
    /// How often it was done here.
    pub times: u32,
    /// How long it took in all, without the work it held.
    pub own_us: f64,
    /// How long it took in all, with the work it held.
    pub spent_us: f64,
    /// The one that took the longest.
    pub longest: Longest,
    /// The node that holds it.
    pub holder: Option<usize>,
    /// The nodes it holds, the one that took the most time in all first.
    pub held: Vec<usize>,
}

impl CallTree {
    /// The work of `segments`.
    #[must_use]
    pub fn of<'a>(segments: impl IntoIterator<Item = &'a Segment>) -> Self {
        let mut nodes: Vec<CallNode> = Vec::new();
        let mut roots = Vec::new();
        let mut found: FxHashMap<(Option<usize>, Key), usize> = FxHashMap::default();
        for segment in segments {
            let places = places(&segment.bars);
            // The node of each bar. A bar comes after what it held, so from the last one back the
            // node of what holds a bar is there before the bar's own.
            let mut node_of: Vec<Option<usize>> = vec![None; places.len()];
            for (at, (bar, place)) in segment.bars.iter().zip(&places).enumerate().rev() {
                if bar.kind == WorkKind::Phase {
                    continue;
                }
                let holder = place.holder.and_then(|holder| node_of[holder]);
                let longest = Longest::at(segment, at);
                let index = *found.entry((holder, key(bar))).or_insert_with(|| {
                    let index = nodes.len();
                    match holder {
                        Some(holder) => nodes[holder].held.push(index),
                        None => roots.push(index),
                    }
                    nodes.push(CallNode {
                        kind: bar.kind,
                        subject: bar.subject,
                        times: 0,
                        own_us: 0.0,
                        spent_us: 0.0,
                        longest,
                        holder,
                        held: Vec::new(),
                    });
                    index
                });
                node_of[at] = Some(index);
                let node = &mut nodes[index];
                node.times += 1;
                node.own_us += place.own_us;
                node.spent_us += bar.spent_us;
                node.longest = node.longest.or(longest);
            }
        }
        let spent: Vec<f64> = nodes.iter().map(|node| node.spent_us).collect();
        // Those that took the same stay in the order they were met.
        let by_spent = |one: &usize, other: &usize| spent[*other].total_cmp(&spent[*one]);
        for node in &mut nodes {
            node.held.sort_by(by_spent);
        }
        roots.sort_by(by_spent);
        Self { nodes, roots }
    }

    /// The nodes that no other holds, the one that took the most time in all first.
    #[must_use]
    pub fn roots(&self) -> &[usize] {
        &self.roots
    }

    /// Every node, a holder before what it holds.
    #[must_use]
    pub fn nodes(&self) -> &[CallNode] {
        &self.nodes
    }
}
