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

    /// The identities of `runs`, the runs of `field` now, each the one [`matched`] gives it or a
    /// new one. Runs at both ends whose text is the same are the same runs: an edit of one place,
    /// which nearly every edit is, compares the runs around it and no others.
    fn follow(
        &mut self,
        field: SemanticsSource,
        runs: &[TextRun],
        source: &mut SemanticsIdentitySource,
    ) -> Result<Vec<SemanticsRegionId>, SemanticsIdentityExhausted> {
        let named = self.fields.entry(field).or_default();
        let head = named.iter().zip(runs).take_while(same).count();
        let tail = named[head..]
            .iter()
            .rev()
            .zip(runs[head..].iter().rev())
            .take_while(same)
            .count();
        let before = head..named.len() - tail;
        let edited = &runs[head..runs.len() - tail];
        let matched = matched(&named[before.clone()], edited);
        let added = matched.iter().filter(|run| run.is_none()).count();
        let mut added = source.allocate(added)?.into_iter();
        let mut stay = matched.iter().flatten().copied().peekable();
        let gone = named[before.clone()]
            .iter()
            .enumerate()
            .filter(|&(at, _)| stay.next_if_eq(&at).is_none());
        give_back(source, gone.map(|(_, run)| run.id));
        let edited: Vec<NamedRun> = edited
            .iter()
            .zip(matched)
            .map(|(run, was)| NamedRun {
                text: run.text().into(),
                id: was.map_or_else(
                    || added.next().expect("BUG: one identity per added run"),
                    |at| named[head + at].id,
                ),
            })
            .collect();
        named.splice(before, edited);
        Ok(named.iter().map(|run| run.id).collect())
    }
}

fn same((named, run): &(&NamedRun, &TextRun)) -> bool {
    *named.text == *run.text()
}

/// Which run of `before` each run of `after` is, `None` for an added one; the runs named rise.
///
/// A run whose text stands once in each is the same run, and so are the equal ones beside it: a log
/// that drops its first line as it takes a new last one, or a word replaced in many lines, leaves
/// every other line itself. The runs between two such are the edited ones, taken one for one from
/// the first.
fn matched(before: &[NamedRun], after: &[TextRun]) -> Vec<Option<usize>> {
    let mut matched = vec![None; after.len()];
    // Up to where the runs of both are matched.
    let (mut old, mut new) = (0, 0);
    for anchor in anchors(before, after)
        .into_iter()
        .chain([(before.len(), after.len())])
    {
        // Another anchor's equal runs reached past this one, whose text stands nowhere else: they
        // took it too.
        if anchor.0 < old {
            continue;
        }
        let ahead = before[old..anchor.0]
            .iter()
            .rev()
            .zip(after[new..anchor.1].iter().rev())
            .take_while(same)
            .count();
        let edited = (new..anchor.1 - ahead).zip(old..anchor.0 - ahead);
        let along = before[anchor.0..]
            .iter()
            .zip(&after[anchor.1..])
            .take_while(same)
            .count();
        let equal = (anchor.1 - ahead..anchor.1 + along).zip(anchor.0 - ahead..);
        for (new, old) in edited.chain(equal) {
            matched[new] = Some(old);
        }
        (old, new) = (anchor.0 + along, anchor.1 + along);
    }
    matched
}

/// The places in `before` and in `after` of the runs whose text stands once in each, the most of
/// them that come in the same order in both.
fn anchors(before: &[NamedRun], after: &[TextRun]) -> Vec<(usize, usize)> {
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
    let in_after = once(after.iter().map(TextRun::text));
    let mut both: Vec<(usize, usize)> = once(before.iter().map(|run| &*run.text))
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
