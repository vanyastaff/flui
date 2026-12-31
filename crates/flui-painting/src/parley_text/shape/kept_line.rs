//! A line of a paragraph, whichever way its shaping holds it: set by Parley among others, or alone
//! as a [`Label`] (ADR-0533 §2). What paints a line, puts a caret on it or measures it reads it here.

use std::ops::Range;

use parley::fontique::Synthesis;
use parley::layout::{BreakReason, PositionedLayoutItem};
use parley::{Cluster, FontData, FontMetrics, Glyph, GlyphRun, Line};

use super::Unpainted;
use super::label::{Label, PlacedLetter};

/// One of the kept lines.
#[derive(Clone)]
pub(in crate::parley_text) enum KeptLine<'l> {
    Set(Line<'l, Unpainted>),
    /// The one line of a label, whose first letter stands `start` from the left of the paragraph.
    Label {
        label: &'l Label,
        start: f32,
    },
}

/// A cluster of a kept line.
pub(in crate::parley_text) enum KeptCluster<'l> {
    Set(Cluster<'l, Unpainted>),
    Letter(PlacedLetter<'l>),
}

/// Glyphs of a kept line that stand beside each other, of one face and one style.
pub(super) enum KeptRun<'l> {
    Set(GlyphRun<'l, Unpainted>),
    Label { label: &'l Label, start: f32 },
}

/// One of two iterators over the same things.
#[derive(Clone)]
enum Either<S, L> {
    Set(S),
    Label(L),
}

impl<T, S: Iterator<Item = T>, L: Iterator<Item = T>> Iterator for Either<S, L> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        match self {
            Self::Set(set) => set.next(),
            Self::Label(label) => label.next(),
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Set(set) => set.size_hint(),
            Self::Label(label) => label.size_hint(),
        }
    }
}

impl<'l> KeptLine<'l> {
    /// The bytes of the text it holds.
    pub(in crate::parley_text) fn text_range(&self) -> Range<usize> {
        match self {
            Self::Set(line) => line.text_range(),
            Self::Label { label, .. } => 0..label.len as usize,
        }
    }

    pub(in crate::parley_text) fn break_reason(&self) -> BreakReason {
        match self {
            Self::Set(line) => line.break_reason(),
            // It ends the text.
            Self::Label { .. } => BreakReason::None,
        }
    }

    /// Where its first cluster starts and how far down its baseline is, as the shaping has it.
    pub(super) fn origin(&self) -> (f32, f32) {
        match self {
            Self::Set(line) => {
                let metrics = line.metrics();
                (metrics.offset + metrics.inline_min_coord, metrics.baseline)
            }
            Self::Label { label, start } => (*start, label.line.baseline),
        }
    }

    /// Its clusters, from the left.
    pub(super) fn clusters(&self) -> impl Iterator<Item = KeptCluster<'l>> + use<'l> {
        match self {
            Self::Set(line) => {
                let clusters = line.runs().flat_map(|run| run.visual_clusters());
                Either::Set(clusters.map(KeptCluster::Set))
            }
            Self::Label { label, .. } => Either::Label(label.letters().map(KeptCluster::Letter)),
        }
    }

    /// Its glyphs, from the left.
    pub(super) fn glyph_runs(&self) -> impl Iterator<Item = KeptRun<'l>> + use<'l> {
        match self {
            Self::Set(line) => Either::Set(line.items().filter_map(|item| match item {
                PositionedLayoutItem::GlyphRun(run) => Some(KeptRun::Set(run)),
                PositionedLayoutItem::InlineBox(_) => None,
            })),
            &Self::Label { label, start } => {
                Either::Label(std::iter::once(KeptRun::Label { label, start }))
            }
        }
    }
}

impl KeptCluster<'_> {
    pub(in crate::parley_text) fn text_range(&self) -> Range<usize> {
        match self {
            Self::Set(cluster) => cluster.text_range(),
            Self::Letter(letter) => letter.text_range(),
        }
    }

    pub(in crate::parley_text) fn is_hard_line_break(&self) -> bool {
        match self {
            Self::Set(cluster) => cluster.is_hard_line_break(),
            Self::Letter(_) => false,
        }
    }

    pub(super) fn is_rtl(&self) -> bool {
        match self {
            Self::Set(cluster) => cluster.is_rtl(),
            Self::Letter(_) => false,
        }
    }

    pub(super) fn advance(&self) -> f32 {
        match self {
            Self::Set(cluster) => cluster.advance(),
            Self::Letter(letter) => letter.advance(),
        }
    }

    pub(super) fn glyph_count(&self) -> usize {
        match self {
            Self::Set(cluster) => cluster.glyphs().count(),
            Self::Letter(_) => 1,
        }
    }

    /// How far past its end its last glyph is drawn from at most: a cluster of several, a letter and
    /// the mark on it, is spaced closer as one.
    pub(super) fn pen_past_its_end(&self) -> f32 {
        match self {
            Self::Set(cluster) => {
                let mut pen = 0.0_f32;
                let pens = cluster.glyphs().map(|glyph| {
                    let at = pen;
                    pen += glyph.advance;
                    at
                });
                let farthest = pens.fold(0.0, f32::max);
                if farthest == 0.0 {
                    return 0.0;
                }
                (farthest - cluster.advance()).max(0.0)
            }
            Self::Letter(_) => 0.0,
        }
    }

    /// The size of the run it is in, and what the run's face reports at that size.
    pub(super) fn face_at_size(&self) -> (f32, FontMetrics) {
        match self {
            Self::Set(cluster) => {
                let run = cluster.run();
                (run.font_size(), *run.font_metrics())
            }
            Self::Letter(letter) => (letter.label.size, letter.label.metrics),
        }
    }
}

impl<'l> KeptRun<'l> {
    pub(super) fn font(&self) -> &'l FontData {
        match self {
            Self::Set(run) => run.run().font(),
            Self::Label { label, .. } => &label.font,
        }
    }

    pub(super) fn synthesis(&self) -> Synthesis {
        match self {
            Self::Set(run) => run.run().synthesis(),
            Self::Label { label, .. } => label.synthesis,
        }
    }

    /// The weight asked for, which the face may lack.
    pub(super) fn weight(&self) -> f32 {
        match self {
            Self::Set(run) => run.run().font_attrs().weight.value(),
            Self::Label { label, .. } => label.weight,
        }
    }

    pub(super) fn font_size(&self) -> f32 {
        match self {
            Self::Set(run) => run.run().font_size(),
            Self::Label { label, .. } => label.size,
        }
    }

    pub(super) fn font_metrics(&self) -> FontMetrics {
        match self {
            Self::Set(run) => *run.run().font_metrics(),
            Self::Label { label, .. } => label.metrics,
        }
    }

    /// Where the face stands on its variation axes, in `F2Dot14` bits.
    pub(super) fn coords(&self) -> impl Iterator<Item = i16> + use<'l> {
        match self {
            Self::Set(run) => {
                let coords = run.run().normalized_coords().iter();
                Either::Set(coords.map(|coord| coord.to_bits()))
            }
            Self::Label { label, .. } => Either::Label(label.coords.iter().copied()),
        }
    }

    pub(super) fn baseline(&self) -> f32 {
        match self {
            Self::Set(run) => run.baseline(),
            Self::Label { label, .. } => label.line.run_baseline,
        }
    }

    pub(super) fn glyph_count(&self) -> usize {
        match self {
            Self::Set(run) => run.glyphs().count(),
            Self::Label { label, .. } => label.count(),
        }
    }

    /// Its glyphs, each where it stands in the paragraph.
    pub(super) fn positioned_glyphs(&self) -> impl Iterator<Item = Glyph> + Clone + use<'l> {
        match self {
            Self::Set(run) => Either::Set(run.positioned_glyphs()),
            &Self::Label { label, start } => Either::Label(label.glyphs(start)),
        }
    }

    /// Its glyphs, each beside its own pen.
    pub(super) fn glyphs_at_their_pens(&self) -> impl Iterator<Item = Glyph> + use<'l> {
        match self {
            Self::Set(run) => Either::Set(run.glyphs()),
            Self::Label { label, .. } => Either::Label(label.glyphs(0.0).map(|glyph| Glyph {
                x: 0.0,
                y: 0.0,
                ..glyph
            })),
        }
    }
}
