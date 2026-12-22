//! The identities of the text runs a field publishes.

use flui_foundation::arena::FrameArena;
use flui_semantics::{
    SemanticsIdentityExhausted, SemanticsIdentitySource, SemanticsRegionId, TextRun,
};
use rustc_hash::FxHashMap;

use super::regions::SemanticsSource;
use super::{BuiltSemanticsNode, SemanticsChild};

/// A run as the last pass published it.
#[derive(Debug)]
struct NamedRun {
    text: Box<str>,
    id: SemanticsRegionId,
}

/// Every field's runs as they were last published, in order (ADR-0487).
///
/// A screen reader takes a position in one call and asks about it in the next, and an edit may be
/// published between the two: a position whose run is gone answers that with an error, and the
/// reader falls silent. So an identity outlives the edit of its run. A run whose text is the same
/// keeps its own wherever an edit before it moved it, and one the edit changed keeps its own too.
/// Only a run the edit added takes a new one, and only one it took away gives its own back.
#[derive(Debug, Default)]
pub(super) struct TextRunIdentities {
    fields: FxHashMap<SemanticsSource, Vec<NamedRun>>,
    /// The identity space ran out before a field's runs were given theirs.
    exhausted: bool,
}

impl TextRunIdentities {
    /// Gives the text runs of every field `roots` build their identities, new ones from `source`.
    /// When the source is exhausted the field keeps its runs without identities, so the owner
    /// publishes it without them and reports it.
    ///
    /// A field built without text gives its runs' identities back, and so does one that no longer
    /// `stands`; one in a kept subtree keeps them. The walk's stack lives in `scratch`.
    pub(super) fn assign<'a, 'f: 'a>(
        &mut self,
        roots: impl IntoIterator<Item = &'a mut BuiltSemanticsNode<'f>>,
        source: &mut SemanticsIdentitySource,
        stands: impl Fn(SemanticsSource) -> bool,
        scratch: &FrameArena,
    ) {
        let mut stack: Vec<&mut BuiltSemanticsNode<'f>, &FrameArena> = Vec::new_in(scratch);
        stack.extend(roots);
        while let Some(node) = stack.pop() {
            if let Some(content) = node.config.text_content() {
                match self.follow(node.source, content.runs(), source) {
                    Ok(ids) => {
                        let content = content
                            .clone()
                            .with_run_identities(ids)
                            .expect("BUG: one identity is assigned per run");
                        node.config.set_text_content(content);
                    }
                    Err(SemanticsIdentityExhausted) if !self.exhausted => {
                        self.exhausted = true;
                        tracing::error!(
                            "semantics identity space exhausted: text fields publish without runs"
                        );
                    }
                    Err(SemanticsIdentityExhausted) => {}
                }
            } else if let Some(runs) = self.fields.remove(&node.source) {
                give_back(source, runs.iter().map(|run| run.id));
            }
            stack.extend(node.children.iter_mut().filter_map(|child| match child {
                SemanticsChild::Built(built) => Some(&mut **built),
                SemanticsChild::Kept(_) => None,
            }));
        }
        self.fields.retain(|&field, runs| {
            let keep = stands(field);
            if !keep {
                give_back(source, runs.iter().map(|run| run.id));
            }
            keep
        });
    }

    /// The identities of `runs`, the runs of `field` now, matched with the ones it had: the runs
    /// at both ends whose text is the same, and between them, where the edit was, one for one from
    /// the first.
    fn follow(
        &mut self,
        field: SemanticsSource,
        runs: &[TextRun],
        source: &mut SemanticsIdentitySource,
    ) -> Result<Vec<SemanticsRegionId>, SemanticsIdentityExhausted> {
        let named = self.fields.entry(field).or_default();
        let same = |(named, run): &(&NamedRun, &TextRun)| *named.text == *run.text();
        let head = named.iter().zip(runs).take_while(same).count();
        let tail = named[head..]
            .iter()
            .rev()
            .zip(runs[head..].iter().rev())
            .take_while(same)
            .count();
        let before = head..named.len() - tail;
        let edited = &runs[head..runs.len() - tail];
        let added = source.allocate(edited.len().saturating_sub(before.len()))?;
        let ids: Vec<SemanticsRegionId> = named[before.clone()]
            .iter()
            .map(|run| run.id)
            .chain(added)
            .collect();
        let (kept, gone) = ids.split_at(edited.len());
        give_back(source, gone.iter().copied());
        named.splice(
            before,
            edited.iter().zip(kept).map(|(run, &id)| NamedRun {
                text: run.text().into(),
                id,
            }),
        );
        Ok(named.iter().map(|run| run.id).collect())
    }
}

fn give_back(source: &mut SemanticsIdentitySource, ids: impl Iterator<Item = SemanticsRegionId>) {
    for id in ids {
        let released = source.release(id);
        debug_assert!(released, "BUG: a kept text run holds its identity");
    }
}
