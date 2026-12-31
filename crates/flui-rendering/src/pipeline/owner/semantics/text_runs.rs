//! The identities of the text runs a field publishes.

use std::sync::Arc;

use flui_foundation::arena::FrameArena;
use flui_semantics::{
    PlacedTextBlock, SemanticsIdentityExhausted, SemanticsIdentitySource, SemanticsRegionId,
    TextBlock,
};
use rustc_hash::FxHashMap;

use super::regions::SemanticsSource;
use super::{BuiltSemanticsNode, SemanticsChild};

/// A block of a field's text as the last pass published it: an identity a run.
#[derive(Debug)]
struct NamedBlock {
    block: TextBlock,
    ids: Arc<[SemanticsRegionId]>,
}

/// A run of an edited block as the last pass published it.
#[derive(Clone, Copy, Debug)]
struct NamedRun<'a> {
    text: &'a str,
    id: SemanticsRegionId,
}

fn runs_of(blocks: &[NamedBlock]) -> impl Iterator<Item = NamedRun<'_>> {
    blocks.iter().flat_map(|named| {
        let runs = named.block.texts().zip(named.ids.iter());
        runs.map(|(text, &id)| NamedRun { text, id })
    })
}

/// Every field's runs as they were last published, in order (ADR-0487).
///
/// A screen reader takes a position in one call and asks about it in the next, and an edit may be
/// published between the two: a position whose run is gone answers that with an error, and the
/// reader falls silent. So an identity outlives the edit of its run, and stays with a line that an
/// edit moved ([`match_between`]). A run the match leaves out takes a new one, and the old run it
/// leaves out gives its own back.
#[derive(Debug, Default)]
pub(super) struct TextRunIdentities {
    fields: FxHashMap<SemanticsSource, Vec<NamedBlock>>,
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
                match self.follow(node.source, content.blocks(), source) {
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
            } else if let Some(blocks) = self.fields.remove(&node.source) {
                give_back(source, runs_of(&blocks).map(|run| run.id));
            }
            stack.extend(node.children.iter_mut().filter_map(|child| match child {
                SemanticsChild::Built(built) => Some(&mut **built),
                SemanticsChild::Kept(_) | SemanticsChild::Run(_) => None,
            }));
        }
        self.fields.retain(|&field, blocks| {
            let keep = stands(field);
            if !keep {
                give_back(source, runs_of(blocks).map(|run| run.id));
            }
            keep
        });
    }

    /// The identities of the runs of `blocks`, the text of `field` now, a list a block. The blocks
    /// before the first change and after the last keep their lists, and no run of them is looked
    /// at. The runs of those between are each given the identity [`matched`] gives it or a new one.
    fn follow(
        &mut self,
        field: SemanticsSource,
        blocks: &[PlacedTextBlock],
        source: &mut SemanticsIdentitySource,
    ) -> Result<Vec<Arc<[SemanticsRegionId]>>, SemanticsIdentityExhausted> {
        let named = self.fields.entry(field).or_default();
        let (head, tail) = kept_ends(named, blocks);
        let replaced = head..named.len() - tail;
        let edited = &blocks[head..blocks.len() - tail];
        let before: Vec<NamedRun<'_>> = runs_of(&named[replaced.clone()]).collect();
        let after: Vec<&str> = edited.iter().flat_map(|at| at.block().texts()).collect();
        let matched = matched(&before, &after);
        let added = matched.iter().filter(|run| run.is_none()).count();
        let mut added = source.allocate(added)?.into_iter();
        let mut stay = matched.iter().flatten().copied().peekable();
        let gone = before
            .iter()
            .enumerate()
            .filter(|&(at, _)| stay.next_if_eq(&at).is_none());
        give_back(source, gone.map(|(_, run)| run.id));
        let mut ids = matched.into_iter().map(|was| {
            was.map_or_else(
                || added.next().expect("BUG: one identity per added run"),
                |at| before[at].id,
            )
        });
        let edited: Vec<NamedBlock> = edited
            .iter()
            .map(|at| NamedBlock {
                block: at.block().clone(),
                ids: ids.by_ref().take(at.block().run_count()).collect(),
            })
            .collect();
        named.splice(replaced, edited);
        Ok(named.iter().map(|named| Arc::clone(&named.ids)).collect())
    }
}

/// How many blocks at the start and, past those, at the end of `before` and `after` are the same.
fn kept_ends(before: &[NamedBlock], after: &[PlacedTextBlock]) -> (usize, usize) {
    let same = |(named, at): &(&NamedBlock, &PlacedTextBlock)| named.block.is(at.block());
    let head = before.iter().zip(after).take_while(same).count();
    let rest = before[head..].iter().rev().zip(after[head..].iter().rev());
    (head, rest.take_while(same).count())
}

/// How many runs at the start and, past those, at the end of `before` and `after` have the same text.
fn equal_ends(before: &[NamedRun<'_>], after: &[&str]) -> (usize, usize) {
    let same = |(named, text): &(&NamedRun<'_>, &&str)| named.text == **text;
    let head = before.iter().zip(after).take_while(same).count();
    let rest = before[head..].iter().rev().zip(after[head..].iter().rev());
    (head, rest.take_while(same).count())
}

/// Which run of `before` each run of `after` is, `None` for an added one; the runs named rise.
fn matched(before: &[NamedRun<'_>], after: &[&str]) -> Vec<Option<usize>> {
    let mut matched = vec![None; after.len()];
    match_between(before, after, 0, &mut matched, GAP_LEVELS);
    matched
}

/// How deep [`match_between`] looks for runs that stand alone in the gaps it leaves: a text made
/// for it could otherwise have one in each of thousands of gaps, one inside the other.
const GAP_LEVELS: u32 = 8;

/// Patience diff: runs with the same text at both ends are the same runs, and so is one whose text
/// stands once in each, of these the most that come in the same order in both; what lies between
/// two of them is matched in the same way. A log that drops its first line as it takes a new last
/// one, or a word replaced in many lines, leaves every other line itself.
///
/// Where no run stands alone the runs are taken for the edited ones, one for one from the first.
/// Among lines that repeat, that can name a line whose text is another's.
///
/// `first` is the place of `before`'s first run in the field's edited runs.
fn match_between(
    before: &[NamedRun<'_>],
    after: &[&str],
    first: usize,
    matched: &mut [Option<usize>],
    levels: u32,
) {
    let (head, tail) = equal_ends(before, after);
    for (at, run) in matched.iter_mut().take(head).enumerate() {
        *run = Some(first + at);
    }
    for from_end in 1..=tail {
        matched[after.len() - from_end] = Some(first + before.len() - from_end);
    }
    let old = head..before.len() - tail;
    let new = head..after.len() - tail;
    if old.is_empty() || new.is_empty() {
        return;
    }
    let first = first + head;
    let (before, after, matched) = (&before[old], &after[new.clone()], &mut matched[new]);
    let alone = if levels == 0 {
        Vec::new()
    } else {
        alone_in_both(before, after)
    };
    if alone.is_empty() {
        for (at, run) in matched.iter_mut().take(before.len()).enumerate() {
            *run = Some(first + at);
        }
        return;
    }
    let (mut old, mut new) = (0, 0);
    for (was, is) in alone.into_iter().chain([(before.len(), after.len())]) {
        let gap = &mut matched[new..is];
        match_between(
            &before[old..was],
            &after[new..is],
            first + old,
            gap,
            levels - 1,
        );
        if let Some(run) = matched.get_mut(is) {
            *run = Some(first + was);
        }
        (old, new) = (was + 1, is + 1);
    }
}

/// The places in `before` and in `after` of the runs whose text stands once in each, the most of
/// them that come in the same order in both.
fn alone_in_both(before: &[NamedRun<'_>], after: &[&str]) -> Vec<(usize, usize)> {
    fn once<'a>(texts: impl Iterator<Item = &'a str>) -> Vec<(&'a str, usize)> {
        let mut sorted: Vec<_> = texts.enumerate().map(|(at, text)| (text, at)).collect();
        sorted.sort_unstable();
        sorted
            .chunk_by(|one, next| one.0 == next.0)
            .filter_map(|equal| match equal {
                [alone] => Some(*alone),
                _ => None,
            })
            .collect()
    }
    let in_after = once(after.iter().copied());
    let mut both: Vec<(usize, usize)> = once(before.iter().map(|run| run.text))
        .into_iter()
        .filter_map(|(text, old)| {
            let found = in_after
                .binary_search_by_key(&text, |&(text, _)| text)
                .ok()?;
            Some((old, in_after[found].1))
        })
        .collect();
    both.sort_unstable();
    longest_rising(&both)
}

/// The longest part of `pairs`, whose first places rise, in which the second ones rise too.
fn longest_rising(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    // For each length, the last pair of the rising part of it that ends lowest; and for each pair,
    // the one before it in the longest part it ends.
    let mut lowest: Vec<usize> = Vec::new();
    let mut previous: Vec<Option<usize>> = Vec::with_capacity(pairs.len());
    for (at, &(_, place)) in pairs.iter().enumerate() {
        let shorter = lowest.partition_point(|&last| pairs[last].1 < place);
        previous.push(shorter.checked_sub(1).map(|length| lowest[length]));
        if shorter == lowest.len() {
            lowest.push(at);
        } else {
            lowest[shorter] = at;
        }
    }
    let mut part: Vec<_> = std::iter::successors(lowest.last().copied(), |&at| previous[at])
        .map(|at| pairs[at])
        .collect();
    part.reverse();
    part
}

fn give_back(source: &mut SemanticsIdentitySource, ids: impl Iterator<Item = SemanticsRegionId>) {
    for id in ids {
        let released = source.release(id);
        debug_assert!(released, "BUG: a kept text run holds its identity");
    }
}
