//! What was written over a value, by place: by one lock of a field's text store, and since the undo
//! history last heard.

use std::ops::Range;

use super::edit_history::Replacement;
use super::editing_text::EditingSnapshot;

/// One stretch of the value before the writes, and what stands in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Stretch {
    /// Its bytes in the value before the writes.
    original: Range<usize>,
    /// The bytes of the working copy that replace them.
    written: Range<usize>,
}

/// What the writes did beside a place of the working copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Beside {
    /// Text before it was written.
    Written,
    /// The text it stands before was written, or what stood on either side is gone.
    Changed,
    /// Nothing: it stands where this place of the value stood before the writes.
    Kept(usize),
}

/// The stretches the writes replaced, in the order of the text and no two touching.
///
/// Writes that touch are one stretch, so what an input method deletes and writes again under one
/// lock is one replace of the value when the lock is released, and a placeholder whose character
/// comes back stays. Which placeholders a single write covered says nothing: a Wayland `done` and
/// two `SetText` calls each write one edit in several.
#[derive(Clone, Debug, Default)]
pub(super) struct ReplacedRanges(Vec<Stretch>);

impl ReplacedRanges {
    /// The working copy's bytes `range` gave way to `len` bytes.
    pub(super) fn record(&mut self, range: &Range<usize>, len: usize) {
        if range.is_empty() && len == 0 {
            return;
        }
        let first = self
            .0
            .partition_point(|stretch| stretch.written.end < range.start);
        let past = self
            .0
            .partition_point(|stretch| stretch.written.start <= range.end);
        let touched = &self.0[first..past];
        let start = touched.first().map_or(range.start, |stretch| {
            stretch.written.start.min(range.start)
        });
        let end = touched
            .last()
            .map_or(range.end, |stretch| stretch.written.end.max(range.end));
        // Between two stretches the working copy is the original, moved by what stands before.
        let origin = |byte: usize, before: Option<&Stretch>| {
            before.map_or(byte, |stretch| {
                stretch.original.end + (byte - stretch.written.end)
            })
        };
        let before = first.checked_sub(1).map(|index| &self.0[index]);
        let original = origin(start, before)..origin(end, touched.last().or(before));
        let moved = |byte: usize| byte - range.len() + len;
        for later in &mut self.0[past..] {
            later.written = moved(later.written.start)..moved(later.written.end);
        }
        let stretch = Stretch {
            original,
            written: start..moved(end),
        };
        self.0.splice(first..past, [stretch]);
    }

    /// How long the stretches were, all together, and what stands in their place.
    pub(super) fn whole(&self) -> Replacement {
        let mut whole = Replacement {
            removed: 0,
            inserted: 0,
        };
        for stretch in &self.0 {
            whole.removed += stretch.original.len();
            whole.inserted += stretch.written.len();
        }
        whole
    }

    /// Begins again, over the value as it is now.
    pub(super) fn forget(&mut self) {
        self.0.clear();
    }

    /// Where the working copy holds what was written, in the order of the text.
    pub(super) fn written(&self) -> impl DoubleEndedIterator<Item = Range<usize>> {
        self.0.iter().map(|stretch| stretch.written.clone())
    }

    /// What the writes did beside `at`, a place of the working copy.
    pub(super) fn beside(&self, at: usize) -> Beside {
        let first = self.0.partition_point(|stretch| stretch.written.end < at);
        match self.0.get(first) {
            Some(stretch) if stretch.written.start < at => Beside::Written,
            Some(stretch) if stretch.written.start == at => Beside::Changed,
            _ => Beside::Kept(match first.checked_sub(1) {
                Some(before) => self.0[before].original.end + (at - self.0[before].written.end),
                None => at,
            }),
        }
    }

    /// `original`, the value the lock opened with, once each stretch replaced its place in it by
    /// what `written`, the working copy, holds there. Without a stretch it is `original` itself: a write
    /// of nothing for nothing leaves none, and the working copy has no placeholders to tell.
    pub(super) fn apply(
        &self,
        original: &EditingSnapshot,
        written: EditingSnapshot,
    ) -> EditingSnapshot {
        if self.0.is_empty() {
            return original.clone();
        }
        let writes = self.0.iter().cloned();
        original.rewritten(
            written,
            writes.map(|stretch| (stretch.original, stretch.written)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies `writes` to a working copy of `original` as a session does, and answers the
    /// recorded stretches, which put together again must give the working copy.
    fn recorded(original: &str, writes: &[(Range<usize>, &str)]) -> Vec<(Range<usize>, String)> {
        let mut working = original.to_owned();
        let mut replaced_ranges = ReplacedRanges::default();
        for (range, text) in writes {
            replaced_ranges.record(range, text.len());
            working.replace_range(range.clone(), text);
        }
        let mut rebuilt = original.to_owned();
        for stretch in replaced_ranges.0.iter().rev() {
            rebuilt.replace_range(stretch.original.clone(), &working[stretch.written.clone()]);
        }
        assert_eq!(rebuilt, working, "{writes:?}");
        let parts = replaced_ranges.0.into_iter();
        parts
            .map(|stretch| (stretch.original, working[stretch.written].to_owned()))
            .collect()
    }

    #[test]
    fn writes_that_touch_are_one_stretch() {
        type Case = (
            &'static [(Range<usize>, &'static str)],
            &'static [(Range<usize>, &'static str)],
        );
        let cases: &[Case] = &[
            (&[(2..4, "")], &[(2..4, "")]),
            // Written again where it was deleted, and once more over that.
            (&[(2..4, ""), (2..2, "xyz"), (3..5, "w")], &[(2..4, "xw")]),
            // Two places, the later one first: the first write moves the second place.
            (&[(6..7, "x"), (1..3, "")], &[(1..3, ""), (6..7, "x")]),
            (&[(1..3, ""), (6..7, "x")], &[(1..3, ""), (8..9, "x")]),
            // A third write that reaches from one to the other joins them.
            (&[(1..2, "aa"), (6..7, "b"), (2..7, "c")], &[(1..6, "ac")]),
            // Beside a stretch, on each side.
            (&[(4..5, "x"), (3..4, "")], &[(3..5, "x")]),
            (&[(4..5, "x"), (5..6, "")], &[(4..6, "x")]),
            // Nothing for nothing is no write.
            (&[(1..2, "a"), (4..4, "")], &[(1..2, "a")]),
        ];
        for (writes, stretches) in cases {
            let expected: Vec<(Range<usize>, String)> = stretches
                .iter()
                .map(|(range, text)| (range.clone(), (*text).to_owned()))
                .collect();
            assert_eq!(recorded("0123456789", writes), expected, "{writes:?}");
        }
    }
}
