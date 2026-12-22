//! The identities of the semantics nodes that regions of a render node host, and the callbacks a
//! pass retains while it assembles them.

use flui_foundation::arena::{FrameArena, FrameVec};
use flui_foundation::geometry::Rect;
use flui_foundation::{RenderId, SlotSet};
use flui_semantics::SemanticsConfiguration;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;

use crate::{error::SemanticsError, storage::RenderTree};

use super::super::paint_poison::PaintPoison;
use super::kept::{KeptSubtrees, SubtreeRecord};
use super::marks::{MarkedPaths, Standing};
use super::{BuiltSemanticsNode, SemanticsChild};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RegionPlacement {
    BeforeChildren,
    AfterChildren,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct RegionSource {
    pub(super) host: RenderId,
    pub(super) placement: RegionPlacement,
    pub(super) key: flui_semantics::SemanticsRegionKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum SemanticsSource {
    Render(RenderId),
    Region(RegionSource),
}

/// A text run's full identity (ADR-0204): an edit that changes any part gives
/// the run a new identity, so an old position never lands on other text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TextRunKey {
    field: SemanticsSource,
    ordinal: usize,
    start: usize,
    text: Box<str>,
}
/// The pipeline keeps the authority across accessibility disable/enable and
/// owner replacement. Only a successfully assembled scope retires missing keys.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct RegionIdentities {
    source: flui_semantics::SemanticsIdentitySource,
    pub(super) retained: FxHashMap<RegionSource, flui_semantics::SemanticsRegionId>,
    /// The announcement queue and announcer node identities, minted from
    /// `source` on first request and kept across owner replacement.
    announcements: Option<flui_semantics::Announcements>,
    /// The identity space ran out before the announcer nodes were minted.
    announcements_exhausted: bool,
    /// Each field's text runs and their identities, kept while the run is
    /// the same: the same node, place, start and text.
    text_runs: FxHashMap<TextRunKey, flui_semantics::SemanticsRegionId>,
    /// The identity space ran out before a field's runs were given theirs.
    text_runs_exhausted: bool,
    /// The fields a pass rebuilt while runs were kept, empty between passes
    /// and kept for the same reason as the lists below.
    rebuilt_fields: FxHashSet<SemanticsSource>,
    /// The render nodes the last assembly walk visited, kept between passes
    /// so a pass reuses the table instead of growing a new one.
    pub(super) visited: SlotSet<RenderId>,
    /// The nodes marked for the pass and the ways to them, kept for its tables.
    pub(super) marks: MarkedPaths,
    /// The subtrees the next pass may keep. Taken out while a pass changes the arena, so a panic
    /// there leaves none and the next pass walks everything.
    pub(in crate::pipeline::owner) kept: KeptSubtrees,
    /// Set by a test that measures a pass and so must not pay for
    /// [`check_against_a_full_walk`](super::full_walk_check::check_against_a_full_walk).
    #[cfg(any(test, feature = "testing"))]
    skip_full_walk_check: bool,
}

pub(super) struct AssemblyRegions<'f> {
    /// Where the pass's scratch lists come from (ADR-0328): each is freed before the level
    /// that listed it returns.
    pub(super) arena: &'f FrameArena,
    /// Where the child lists of the nodes the pass builds come from: they outlive the level
    /// that built them, and in [`Self::arena`] would sit above every list freed after them.
    pub(super) built: &'f FrameArena,
    /// The render nodes this pass walked, in the table the previous pass grew:
    /// a [`SlotSet`], since emptying it costs what it holds, where a hash
    /// table's clear walks every bucket the largest pass grew.
    pub(super) visited: SlotSet<RenderId>,
    /// The render objects whose paint panicked: the frame drew none of their children, so
    /// the walks visit none of them either (ADR-0478 §4).
    pub(super) paint_poison: &'f PaintPoison,
    pub(super) authored: FxHashSet<RegionSource>,
    pub(super) duplicate: Option<RegionSource>,
    pub(super) invalid_sort_key: Option<RenderId>,
    /// Where a pointer reaches each region the pass authored that it reaches
    /// on less than its rect, in root logical pixels, until the region's node
    /// takes them. Kept beside the nodes, not in them: few regions have any,
    /// and every node the pass builds would pay for the field.
    pub(super) hit_rects: FxHashMap<RegionSource, Vec<Rect<f64>>>,
    /// The records this pass made of the children it walked.
    pub(super) staged: FrameVec<'f, (RenderId, SubtreeRecord)>,
    pub(super) standing: Standing<'f>,
    /// How many render nodes this pass described.
    pub(super) described: usize,
    /// The pass kept a subtree it has to see into, or one whose nodes are gone: it walks again.
    pub(super) kept_too_much: bool,
    /// How many children this pass took from the last one.
    pub(super) kept_subtrees: usize,
    pub(super) callbacks: AssemblyCallbacks,
}

impl<'f> AssemblyRegions<'f> {
    /// Regions for a pass that takes its scratch lists from `arena`, builds its nodes' child
    /// lists in `built` and walks into the table of `visited`, emptied.
    pub(super) fn reusing(
        arena: &'f FrameArena,
        built: &'f FrameArena,
        mut visited: SlotSet<RenderId>,
        paint_poison: &'f PaintPoison,
    ) -> Self {
        visited.clear();
        Self {
            arena,
            built,
            visited,
            paint_poison,
            authored: FxHashSet::default(),
            duplicate: None,
            invalid_sort_key: None,
            hit_rects: FxHashMap::default(),
            staged: Vec::new_in(built),
            standing: Standing::new(built),
            described: 0,
            kept_too_much: false,
            kept_subtrees: 0,
            callbacks: AssemblyCallbacks::default(),
        }
    }

    /// Empties what a walk left, for a second one that keeps nothing. The handlers it met
    /// stay pinned until the pass ends.
    pub(super) fn start_over(&mut self) {
        self.visited.clear();
        self.authored.clear();
        self.duplicate = None;
        self.invalid_sort_key = None;
        self.hit_rects.clear();
        self.staged.clear();
        self.standing.clear();
        self.described = 0;
        self.kept_too_much = false;
        self.kept_subtrees = 0;
    }

    /// Drops the records staged from the `since`th on that list the node of `source`.
    pub(super) fn forget_records_of(&mut self, source: SemanticsSource, since: usize) {
        if let SemanticsSource::Render(id) = source {
            let identity = flui_semantics::AccessibilityNodeId::from(id);
            let mut index = since;
            while let Some((_, record)) = self.staged.get(index) {
                if record.lists(identity) {
                    self.staged.swap_remove(index);
                } else {
                    index += 1;
                }
            }
        }
    }
}

/// The nodes a pass took out of the tree. A change that stops where it was made replaces one node.
pub(super) type ReplacedNodes = SmallVec<[flui_semantics::SemanticsNode; 1]>;

/// Pins executable ownership before folding can replace a receiver's handler
/// or discard a blocked, clipped or fallback contributor. Topology and metadata
/// remain ordinary temporary values; only the opaque captures need this custody.
/// So do those of the nodes that left the tree, once the tree is whole again.
#[derive(Default)]
pub(super) struct AssemblyCallbacks {
    actions: Vec<flui_semantics::SemanticsActionHandler>,
    assistive_focus: Vec<flui_semantics::AssistiveFocusHandler>,
    /// The nodes the pass took out of the tree.
    pub(super) replaced: ReplacedNodes,
    pub(super) rejected: bool,
}

impl AssemblyCallbacks {
    pub(super) fn retain(&mut self, config: &SemanticsConfiguration) {
        self.actions
            .extend(config.registered_action_handlers().cloned());
        self.assistive_focus
            .extend(config.assistive_focus_handlers().iter().cloned());
    }
}

impl Drop for AssemblyCallbacks {
    fn drop(&mut self) {
        let mut recovery = flui_foundation::panic::PanicRecovery::new();
        if self.rejected {
            recovery.inherit_failure();
        }
        for mut node in std::mem::take(&mut self.replaced) {
            std::mem::take(node.config_mut()).retire(&mut recovery.scope());
        }
        for handler in std::mem::take(&mut self.actions) {
            recovery.retire(handler);
        }
        for handler in std::mem::take(&mut self.assistive_focus) {
            recovery.retire(handler);
        }
        recovery.finish();
    }
}

impl RegionIdentities {
    /// Whether a pass that kept a subtree is checked against a walk of the
    /// whole tree: in debug builds with the `testing` feature, unless a test
    /// turned it off.
    #[cfg(any(test, feature = "testing"))]
    pub(super) fn checks_full_walk(&self) -> bool {
        cfg!(debug_assertions) && !self.skip_full_walk_check
    }

    /// Turns the check against a full walk on or off.
    #[cfg(any(test, feature = "testing"))]
    pub(in crate::pipeline::owner) fn set_checks_full_walk(&mut self, checks: bool) {
        self.skip_full_walk_check = !checks;
    }

    /// The presentation's announcement queue, minting the two announcer
    /// identities on first use. `None` once the identity space is exhausted,
    /// reported once.
    pub(in crate::pipeline::owner) fn announcements(
        &mut self,
    ) -> Option<flui_semantics::Announcements> {
        if self.announcements.is_none() && !self.announcements_exhausted {
            if let Ok(ids) = self.source.allocate(2) {
                self.announcements = Some(flui_semantics::Announcements::new(ids[0], ids[1]));
            } else {
                self.announcements_exhausted = true;
                tracing::error!(
                    "semantics identity space exhausted: this presentation cannot announce"
                );
            }
        }
        self.announcements.clone()
    }

    /// Gives the text runs of every field `roots` build their identities:
    /// a run seen before keeps its own, a new one takes one from the source.
    /// When the source is exhausted the field keeps its runs without
    /// identities, so the owner publishes it without them and reports it.
    /// A field built again forgets the runs it no longer has; one in a kept
    /// subtree keeps them all.
    ///
    /// The walk's stack lives in `scratch`. Which fields were rebuilt matters
    /// only to runs kept from earlier passes, so with none kept the pass
    /// records nothing.
    pub(super) fn assign_text_runs<'a, 'f: 'a>(
        &mut self,
        roots: impl IntoIterator<Item = &'a mut BuiltSemanticsNode<'f>>,
        tree: &RenderTree,
        scratch: &FrameArena,
    ) {
        let mut stack: Vec<&mut BuiltSemanticsNode<'f>, &FrameArena> = Vec::new_in(scratch);
        stack.extend(roots);
        let kept_runs = !self.text_runs.is_empty();
        let mut rebuilt = std::mem::take(&mut self.rebuilt_fields);
        debug_assert!(rebuilt.is_empty(), "BUG: a pass left its rebuilt fields");
        let mut live = FxHashSet::default();
        while let Some(node) = stack.pop() {
            if kept_runs {
                rebuilt.insert(node.source);
            }
            if let Some(content) = node.config.text_content() {
                let keys: Vec<TextRunKey> = content
                    .runs()
                    .iter()
                    .enumerate()
                    .map(|(ordinal, run)| TextRunKey {
                        field: node.source,
                        ordinal,
                        start: run.byte_range().start,
                        text: run.text().into(),
                    })
                    .collect();
                let missing: Vec<&TextRunKey> = keys
                    .iter()
                    .filter(|key| !self.text_runs.contains_key(*key))
                    .collect();
                match self.source.allocate(missing.len()) {
                    Ok(ids) => {
                        for (key, id) in missing.into_iter().zip(ids) {
                            self.text_runs.insert(key.clone(), id);
                        }
                        let ids = keys.iter().map(|key| self.text_runs[key]).collect();
                        let content = content
                            .clone()
                            .with_run_identities(ids)
                            .expect("BUG: one identity is assigned per run");
                        node.config.set_text_content(content);
                    }
                    Err(_) if !self.text_runs_exhausted => {
                        self.text_runs_exhausted = true;
                        tracing::error!(
                            "semantics identity space exhausted: text fields publish without runs"
                        );
                    }
                    Err(_) => {}
                }
                live.extend(keys);
            }
            stack.extend(node.children.iter_mut().filter_map(|child| match child {
                SemanticsChild::Built(built) => Some(&mut **built),
                SemanticsChild::Kept(_) => None,
            }));
        }
        let retained = &self.retained;
        let identities = &mut self.source;
        self.text_runs.retain(|key, id| {
            let keep = live.contains(key)
                || (!rebuilt.contains(&key.field)
                    && match key.field {
                        SemanticsSource::Render(id) => tree.contains(id),
                        SemanticsSource::Region(source) => retained.contains_key(&source),
                    });
            if !keep {
                let released = identities.release(*id);
                debug_assert!(released, "BUG: a kept text run holds its identity");
            }
            keep
        });
        rebuilt.clear();
        self.rebuilt_fields = rebuilt;
    }
    /// Spends the identity source.
    #[cfg(any(test, feature = "testing"))]
    pub(in crate::pipeline::owner) fn exhaust(&mut self) {
        self.source.exhaust();
    }

    /// The queue, if one was requested.
    pub(in crate::pipeline::owner) fn existing_announcements(
        &self,
    ) -> Option<&flui_semantics::Announcements> {
        self.announcements.as_ref()
    }

    pub(super) fn prepare(
        &mut self,
        regions: &AssemblyRegions<'_>,
        tree: &RenderTree,
    ) -> Result<(), SemanticsError> {
        if let Some(host) = regions.invalid_sort_key {
            return Err(SemanticsError::InvalidSortKey { host });
        }
        if let Some(source) = regions.duplicate {
            return Err(SemanticsError::DuplicateRegion {
                host: source.host,
                key: source.key.0,
            });
        }
        let missing: Vec<_> = regions
            .authored
            .iter()
            .copied()
            .filter(|source| !self.retained.contains_key(source))
            .collect();
        let ids = self
            .source
            .allocate(missing.len())
            .map_err(|_| SemanticsError::RegionIdentityExhausted)?;
        let identities = &mut self.source;
        self.retained.retain(|source, id| {
            let keep = tree.contains(source.host)
                && (!regions.visited.contains(source.host) || regions.authored.contains(source));
            if !keep {
                let released = identities.release(*id);
                debug_assert!(released, "BUG: a retained region holds its identity");
            }
            keep
        });
        self.retained.extend(missing.into_iter().zip(ids));
        Ok(())
    }
}
