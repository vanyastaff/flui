//! The boxes of a painter's placeholders: what one measurement gives their text, and where its
//! layout put them (ADR-0452 §4).

use std::cell::OnceCell;

use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

use super::TextPainter;
use crate::parley_text::{InlineBoxSpec, ParagraphLayout};
use crate::text_boundaries::OBJECT_REPLACEMENT;
use crate::text_layout::TextLayoutError;
use crate::typography::{
    InlineSpan, PlaceholderAlignment, PlaceholderDimensions, PlaceholderOrdinal, PlaceholderSize,
};

/// The boxes of one text, in its order. A text with a few holds them inline: they are read at
/// every layout, also at one that has nothing to lay out.
pub(super) type Boxes = SmallVec<[InlineBoxSpec; 4]>;

/// The boxes of `text`'s placeholders, `dimensions` those of its measured ones by ordinal.
pub(super) fn boxes_of(
    text: &InlineSpan,
    dimensions: &[PlaceholderDimensions],
) -> Result<Boxes, TextLayoutError> {
    let mut boxes = Boxes::new();
    let mut measured = 0;
    for (offset, placeholder) in text.placeholders() {
        let dimensions = match placeholder.size {
            PlaceholderSize::Fixed {
                width,
                height,
                baseline_offset,
            } => PlaceholderDimensions {
                width,
                height,
                baseline_offset,
            },
            PlaceholderSize::Measured => {
                let own = dimensions.get(measured);
                measured += 1;
                // The count tells once the whole text is read.
                let Some(own) = own else { continue };
                *own
            }
        };
        boxes.push(InlineBoxSpec::try_new(
            offset,
            dimensions,
            placeholder.alignment,
        )?);
    }
    counted(measured, dimensions)?;
    Ok(boxes)
}

/// The boxes of `text`, a text of one style, `offsets` the bytes they stand at and `dimensions`
/// their sizes, each on the baseline.
pub(super) fn boxes_at(
    text: &str,
    offsets: &[usize],
    dimensions: &[PlaceholderDimensions],
) -> Result<Boxes, TextLayoutError> {
    counted(offsets.len(), dimensions)?;
    let mut free = 0;
    let mut boxes = Boxes::with_capacity(offsets.len());
    for (&offset, &dimensions) in offsets.iter().zip(dimensions) {
        let mut rest = text.get(offset..).unwrap_or_default().chars();
        if offset < free || rest.next() != Some(OBJECT_REPLACEMENT) {
            return Err(TextLayoutError::InvalidPlaceholderOffset { offset });
        }
        free = offset + OBJECT_REPLACEMENT.len_utf8();
        let alignment = PlaceholderAlignment::Baseline;
        boxes.push(InlineBoxSpec::try_new(offset, dimensions, alignment)?);
    }
    Ok(boxes)
}

fn counted(measured: usize, dimensions: &[PlaceholderDimensions]) -> Result<(), TextLayoutError> {
    let supplied = dimensions.len();
    if measured == supplied {
        Ok(())
    } else {
        Err(TextLayoutError::PlaceholderCount { measured, supplied })
    }
}

/// Where a layout put the measured placeholders of its text, by ordinal, once one is asked for.
#[derive(Debug, Default)]
pub(super) struct PlaceholderRects(OnceCell<Box<[Option<Rect<f64>>]>>);

impl PlaceholderRects {
    /// Those of `layout`, a layout of `text`.
    fn of(&self, text: Option<&InlineSpan>, layout: &ParagraphLayout) -> &[Option<Rect<f64>>] {
        self.0.get_or_init(|| {
            let placeholders = text.into_iter().flat_map(InlineSpan::placeholders);
            layout
                .box_rects()
                .into_iter()
                .zip(placeholders)
                .filter(|(_, (_, placeholder))| placeholder.is_measured())
                .map(|(rect, _)| rect)
                .collect()
        })
    }
}

impl TextPainter {
    /// Where the committed layout put the measured placeholder at `ordinal`, from the top-left of
    /// the text: `None` for one the layout hides or cuts, and for an ordinal the text does not
    /// hold.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    pub fn placeholder_rect(&self, ordinal: PlaceholderOrdinal) -> Option<Rect<f64>> {
        *self.placeholder_rects().get(ordinal.index())?
    }

    /// Where the committed layout put each measured placeholder of the text, in ordinal order:
    /// one entry for each, `None` where the layout hides or cuts it.
    ///
    /// # Panics
    ///
    /// Panics if [`layout`](Self::layout) has not been called.
    #[must_use]
    pub fn placeholder_rects(&self) -> &[Option<Rect<f64>>] {
        let cache = self.laid_out("placeholder_rects");
        cache.placeholders.of(self.text.as_ref(), &cache.layout)
    }
}
