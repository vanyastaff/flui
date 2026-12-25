//! What a paragraph holds for its links and its selection.

use flui_layer::LayerLink;
use flui_painting::styling::Color;
use flui_semantics::SemanticsAnchor;

use super::links::{ShownLinksListener, SpanRuns, TextLinkFocus, TextLinkRoute};

/// What answers the links of a paragraph and shows its selection. Most text has neither, so a
/// paragraph holds this behind a pointer, made when a field is first set and kept from then on.
#[derive(Debug)]
pub(super) struct Interaction {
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
    /// The anchor a selection area registered this text under, while it is
    /// selectable: it then publishes its runs (ADR-0214).
    pub(super) selectable: Option<SemanticsAnchor>,
    /// The bytes of the text to highlight as selected, if any.
    pub(super) selection: Option<std::ops::Range<usize>>,
    /// The highlight behind the selected glyphs.
    pub(super) selection_color: Color,
    /// Where the selection's start is published for a handle, if anywhere.
    pub(super) start_handle: Option<LayerLink>,
    /// Where the selection's end is published for a handle, if anywhere.
    pub(super) end_handle: Option<LayerLink>,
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
            runs: SpanRuns::NONE,
            link_routes: Vec::new(),
            link_focus: None,
            shown_links_listener: None,
            shown_links: Vec::new(),
            selectable: None,
            selection: None,
            selection_color: Color::TRANSPARENT,
            start_handle: None,
            end_handle: None,
        }
    }
}
