//! Where the boxes in a paragraph's text are seen (ADR-0452 §3).

use flui_foundation::geometry::Rect;
use parley::Layout;
use parley::layout::PositionedLayoutItem;
use smallvec::SmallVec;

use super::ParagraphLayout;
use super::kept_line::KeptLine;
use super::shown::{ShownLine, Shows};
use super::text_box::box_from;

/// A box in the text: the byte it stands at and its size.
struct BoxInText {
    at: usize,
    width: f32,
    height: f32,
}

impl ParagraphLayout {
    /// Where each box of the text is seen, in text order: `None` for one an ellipsis stands for
    /// and for one on a line that is left out.
    pub(crate) fn box_rects(&self) -> Vec<Option<Rect<f64>>> {
        let boxes: SmallVec<[BoxInText; 8]> = self
            .parley_lines()
            .into_iter()
            .flat_map(Layout::inline_boxes)
            .map(|set| BoxInText {
                at: set.index,
                width: set.width,
                height: set.height,
            })
            .collect();
        let mut rects = vec![None; boxes.len()];
        if boxes.is_empty() {
            return rects;
        }
        for line in self.shown_lines() {
            place(&line, &boxes, &mut rects);
        }
        rects
    }
}

/// Puts where `line` shows each of `boxes` in its place in `rects`.
fn place(line: &ShownLine<'_>, boxes: &[BoxInText], rects: &mut [Option<Rect<f64>>]) {
    let KeptLine::Set(set) = &line.line else {
        return;
    };
    let bytes = set.text_range();
    if !boxes.iter().any(|of| bytes.contains(&of.at)) {
        return;
    }
    // How far above the baseline the top of each box is: the same where the line is lowered.
    let baseline = set.metrics().baseline;
    let over: SmallVec<[(u64, f32); 8]> = set
        .items()
        .filter_map(|item| match item {
            PositionedLayoutItem::InlineBox(placed) => Some((placed.id, baseline - placed.y)),
            PositionedLayoutItem::GlyphRun(_) => None,
        })
        .collect();
    for piece in line.pieces() {
        let Shows::Cluster(cluster) = &piece.shows else {
            continue;
        };
        let at = cluster.text_range().start;
        let Ok(index) = boxes.binary_search_by_key(&at, |of| of.at) else {
            continue;
        };
        let Some(&(_, over)) = over.iter().find(|&&(id, _)| id == index as u64) else {
            continue;
        };
        let (of, top) = (&boxes[index], line.baseline - over);
        rects[index] = Some(box_from(
            piece.left,
            top,
            piece.left + of.width,
            top + of.height,
        ));
    }
}
