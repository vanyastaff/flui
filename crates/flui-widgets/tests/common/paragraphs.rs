//! The paragraphs of a mounted window as a selection reads them: the plain text each shows,
//! the bytes it paints highlighted, the colour of that highlight and where it sits, copied
//! out of `RenderParagraph` by one [`Frame::read_all`](flui_testing::frame::Frame::read_all).

use std::ops::Range;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Rect;
use flui_objects::RenderParagraph;
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::scenario::{Headless, Target, Tester};

/// One `RenderParagraph` of the window, as it was laid out and painted last.
#[derive(Clone, Debug)]
pub struct ParagraphSnapshot {
    /// The plain text the paragraph shows.
    pub text: String,
    /// The bytes of [`text`](Self::text) that paint highlighted.
    pub selection: Option<Range<usize>>,
    /// The colour of that highlight.
    pub selection_color: Color,
    /// The direction the paragraph is laid out in, when one is set.
    pub text_direction: Option<TextDirection>,
    /// The paragraph's box in the window.
    pub rect: Rect<f64>,
}

impl ParagraphSnapshot {
    /// The window point `fraction` of the way across the paragraph, at its vertical middle.
    pub fn at(&self, fraction: f64) -> LogicalPoint {
        LogicalPoint::new(
            self.rect.left() + self.rect.width() * fraction,
            self.rect.top() + self.rect.height() / 2.0,
        )
    }

    /// The window point `width` along the paragraph's left edge, at its vertical middle.
    pub fn along(&self, width: f64) -> LogicalPoint {
        LogicalPoint::new(
            self.rect.left() + width,
            self.rect.top() + self.rect.height() / 2.0,
        )
    }
}

/// Every paragraph of the window, in tree order.
pub fn paragraphs<S>(t: &mut Tester<Headless<S>>) -> Vec<ParagraphSnapshot>
where
    Headless<S>: Target,
{
    t.frame()
        .read_all::<RenderParagraph, _>(|paragraph: &RenderParagraph| {
            (
                paragraph
                    .painter()
                    .text()
                    .map_or_default(flui_painting::typography::InlineSpan::to_plain_text)
                    .to_string(),
                paragraph.selection(),
                paragraph.selection_color(),
                paragraph.painter().text_direction(),
            )
        })
        .into_iter()
        .map(
            |(geometry, (text, selection, selection_color, text_direction))| ParagraphSnapshot {
                text,
                selection,
                selection_color,
                text_direction,
                rect: geometry
                    .rect()
                    .expect("a paragraph of the frame is laid out and placed"),
            },
        )
        .collect::<Vec<ParagraphSnapshot>>()
}

/// The paragraph whose text contains `words`.
///
/// # Panics
///
/// When no paragraph, or more than one, shows `words`.
pub fn paragraph_with<S>(t: &mut Tester<Headless<S>>, words: &str) -> ParagraphSnapshot
where
    Headless<S>: Target,
{
    let all = paragraphs(t);
    let mut paragraph_snapshots = all
        .iter()
        .filter(|paragraph| paragraph.text.contains(words));
    let found = paragraph_snapshots
        .next()
        .unwrap_or_else(|| panic!("no paragraph shows {words:?}: {all:?}"));
    assert!(
        paragraph_snapshots.next().is_none(),
        "more than one paragraph shows {words:?}: {all:?}"
    );
    found.clone()
}
