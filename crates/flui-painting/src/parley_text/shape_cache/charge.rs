//! What the kept paragraphs are counted for, and how much of it the cache holds alone.
//!
//! A text a page shows is held by its painters, and a cache that counts it keeps nothing more by
//! letting it go: the shaping, the glyphs and the painting are the same allocations. What the
//! cache costs is what it holds alone, and that is known at any moment: each painter's hold is
//! counted as it is taken and given back.

use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};

/// How many paragraphs are kept, and how many bytes they hold: all of them, and what no painter does.
///
/// Counted without a lock: a painter goes with its render object, which may be dropped on
/// another thread. A hold taken and one given back there may be counted in either order, so a
/// count is below zero for a moment.
#[derive(Clone, Debug, Default)]
pub(super) struct KeptTotals(Arc<Counts>);

#[derive(Debug, Default)]
struct Counts {
    paragraphs: AtomicIsize,
    all: AtomicIsize,
    idle: AtomicIsize,
}

impl KeptTotals {
    pub(super) fn paragraphs(&self) -> usize {
        counted(&self.0.paragraphs)
    }

    /// Their bytes.
    pub(super) fn all(&self) -> usize {
        counted(&self.0.all)
    }

    /// Counts one paragraph more, or one less.
    pub(super) fn count(&self, change: isize) {
        add(&self.0.paragraphs, change);
    }

    /// Those of what no painter holds.
    pub(super) fn idle(&self) -> usize {
        counted(&self.0.idle)
    }
}

fn add(count: &AtomicIsize, bytes: isize) {
    count.fetch_add(bytes, Ordering::Relaxed);
}

fn counted(bytes: &AtomicIsize) -> usize {
    usize::try_from(bytes.load(Ordering::Relaxed)).unwrap_or(0)
}

/// What kept paragraphs hold together: a shaping, which the ones cut from one text share, or what
/// one has beside it. It is counted once while any of them is kept, and is idle while no painter
/// holds one of them.
pub(in crate::parley_text) struct Charge {
    /// The painters in the low half, each a [`PAINTER`], and the kept paragraphs in the high one, each
    /// a [`PARAGRAPH`]: one word, so that whether it is idle changes at one moment.
    holders: AtomicU64,
    bytes: isize,
    kept: KeptTotals,
}

const PAINTER: u64 = 1;
const PARAGRAPH: u64 = 1 << 32;

/// How many of `holders` are painters.
fn painters(holders: u64) -> u64 {
    holders % PARAGRAPH
}

/// Whether a kept paragraph is among `holders`.
fn is_kept(holders: u64) -> bool {
    holders >= PARAGRAPH
}

impl Charge {
    /// `bytes`, held by nothing yet, which count in `kept`.
    pub(super) fn new(bytes: usize, kept: &KeptTotals) -> Self {
        Self {
            holders: AtomicU64::new(0),
            bytes: bytes.cast_signed(),
            kept: kept.clone(),
        }
    }

    /// What it counts in.
    pub(super) fn totals(&self) -> &KeptTotals {
        &self.kept
    }

    /// Counts a paragraph kept that holds it.
    pub(super) fn keep(&self) {
        let before = self.holders.fetch_add(PARAGRAPH, Ordering::Relaxed);
        if !is_kept(before) {
            add(&self.kept.0.all, self.bytes);
            if painters(before) == 0 {
                add(&self.kept.0.idle, self.bytes);
            }
        }
    }

    /// Counts a paragraph that held it let go of.
    pub(super) fn let_go(&self) {
        let before = self.holders.fetch_sub(PARAGRAPH, Ordering::Relaxed);
        if !is_kept(before - PARAGRAPH) {
            add(&self.kept.0.all, -self.bytes);
            if painters(before) == 0 {
                add(&self.kept.0.idle, -self.bytes);
            }
        }
    }

    /// Counts a painter that holds it from now on.
    pub(super) fn lend(&self) {
        let before = self.holders.fetch_add(PAINTER, Ordering::Relaxed);
        if is_kept(before) && painters(before) == 0 {
            add(&self.kept.0.idle, -self.bytes);
        }
    }

    /// Counts a painter that held it gone.
    pub(super) fn give_back(&self) {
        let before = self.holders.fetch_sub(PAINTER, Ordering::Relaxed);
        if is_kept(before) && painters(before) == 1 {
            add(&self.kept.0.idle, self.bytes);
        }
    }

    /// Whether a painter holds it.
    pub(super) fn is_lent(&self) -> bool {
        painters(self.holders.load(Ordering::Relaxed)) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::{Charge, KeptTotals};

    const BYTES: usize = 100;

    /// What `steps` leaves, taken from one of nothing: how many paragraphs and painters hold the
    /// charge. `None` where a step gives back a hold nothing has.
    fn holders(steps: &[usize]) -> Option<(u32, u32)> {
        steps
            .iter()
            .try_fold((0_u32, 0_u32), |(paragraphs, painters), step| {
                Some(match step {
                    0 => (paragraphs + 1, painters),
                    1 => (paragraphs.checked_sub(1)?, painters),
                    2 => (paragraphs, painters + 1),
                    _ => (paragraphs, painters.checked_sub(1)?),
                })
            })
    }

    /// Paragraphs and painters come and go in every order of seven steps. The charge counts once
    /// while a paragraph is kept, and as idle while no painter holds it then.
    #[test]
    fn a_charge_counts_once_in_every_order() {
        const STEPS: u32 = 7;
        let mut met = 0;
        for order in 0..4_usize.pow(STEPS) {
            let steps: Vec<usize> = (0..STEPS).map(|at| order / 4_usize.pow(at) % 4).collect();
            let Some((paragraphs, painters)) = holders(&steps) else {
                continue;
            };
            met += 1;
            let kept = KeptTotals::default();
            let charge = Charge::new(BYTES, &kept);
            for step in &steps {
                match step {
                    0 => charge.keep(),
                    1 => charge.let_go(),
                    2 => charge.lend(),
                    _ => charge.give_back(),
                }
            }
            let all = if paragraphs > 0 { BYTES } else { 0 };
            let idle = if painters == 0 { all } else { 0 };
            assert_eq!((kept.all(), kept.idle()), (all, idle), "{steps:?}");
            assert_eq!(charge.is_lent(), painters > 0, "{steps:?}");
        }
        assert!(met > 1000, "{met} orders");
    }
}
