//! What a paragraph holds for its links and its selection.

use std::cell::RefCell;
use std::ops::Range;

use flui_painting::styling::Color;
use flui_semantics::SemanticsAnchor;

use super::super::leaders::TextLeaders;
use super::cut::ToldOfCut;
use super::links::{ShownLinksListener, SpanRuns, TextLinkFocus, TextLinkRoute};
use crate::SubtreeAnchor;

/// Anchor and one-shot run-range memoization for a selectable paragraph, boxed
/// so `Interaction::NONE` remains static-promotable (`Freeze`) and non-selectable
/// interactions pay only 8 bytes.
#[derive(Debug)]
pub(super) struct SelectableParagraph {
    pub(super) anchor: SemanticsAnchor,
    pub(super) last_run_ranges: RefCell<Option<Vec<Range<usize>>>>,
}

impl SelectableParagraph {
    pub(super) const fn new(anchor: SemanticsAnchor) -> Self {
        Self {
            anchor,
            last_run_ranges: RefCell::new(None),
        }
    }
}

/// What answers the links of a paragraph, shows its selection and names it. Most text has none, so a
/// paragraph holds this behind a pointer, made when a field is first set and kept from then on.
#[derive(Debug)]
pub(super) struct Interaction {
    /// Where the paragraph publishes its own id while it is mounted, for
    /// whoever measures its glyphs.
    pub(super) anchor: Option<SubtreeAnchor>,
    /// The text cut where its link or cursor changes.
    pub(super) runs: SpanRuns,
    /// How the owner reaches each link, in
    /// [`InlineSpan::links`](flui_painting::typography::InlineSpan::links) order;
    /// empty while nothing handles them.
    pub(super) link_routes: Vec<TextLinkRoute>,
    /// The link holding the primary keyboard focus.
    pub(super) link_focus: Option<TextLinkFocus>,
    /// Told which links have glyphs after a layout that changed it.
    pub(super) shown_links_listener: Option<ShownLinksListener>,
    /// What the listener was last told.
    pub(super) shown_links: Vec<bool>,
    /// Told whether the text is cut after a layout that changed it.
    pub(super) cut_listener: Option<ToldOfCut>,
    /// The anchor a selection area registered this text under, while it is
    /// selectable: it then publishes its runs (ADR-0214).
    pub(super) selectable: Option<Box<SelectableParagraph>>,
    /// The bytes of the text to highlight as selected, if any.
    pub(super) selection: Option<std::ops::Range<usize>>,
    /// The highlight behind the selected glyphs.
    pub(super) selection_color: Color,
    /// The places in the text it publishes: a selection's ends for their handles among them.
    pub(super) leaders: TextLeaders,
}

impl Interaction {
    /// What a paragraph without one reads.
    pub(super) const NONE: &'static Self = &Self::none();

    /// That of a text cut into `runs`, where there are any.
    pub(super) fn of(runs: SpanRuns) -> Option<Box<Self>> {
        (runs != SpanRuns::NONE).then(|| {
            Box::new(Self {
                runs,
                ..Self::none()
            })
        })
    }

    pub(super) const fn none() -> Self {
        Self {
            anchor: None,
            runs: SpanRuns::NONE,
            link_routes: Vec::new(),
            link_focus: None,
            shown_links_listener: None,
            shown_links: Vec::new(),
            cut_listener: None,
            selectable: None,
            selection: None,
            selection_color: Color::TRANSPARENT,
            leaders: TextLeaders::NONE,
        }
    }
}
