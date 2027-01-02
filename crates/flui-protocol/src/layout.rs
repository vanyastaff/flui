//! Where an element stands and by whose doing (ADR-0582): how far its content is off the centre of
//! the box drawn around it, the gaps between it and its neighbours, and the render object each
//! part of either comes from, with the line of the application that made it.
//!
//! Distances are in the window's logical pixels, to a hundredth. What is measured is what is
//! drawn: a wrapper that draws nothing is a cause and never a box, a shadow is left out, and a
//! text is as wide as its letters and as tall as its lines.

mod lines;
mod moved;
mod pin;

pub use moved::{LayoutShiftsParams, LayoutShiftsReading};
pub use pin::{LayoutPin, LayoutShift, LayoutShifts, PinnedElement, ShiftedPlace};

use crate::geometry::{LogicalInsets, LogicalRect};
use crate::inspect::InspectHandle;
use crate::overlay::SourceLocation;
use crate::tree::ElementRef;

/// Distances that differ by no more than this, in logical pixels, are the same to the eye.
const SAME: f64 = 0.5;

/// `layout.explain`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ExplainParams {
    /// The element.
    pub element: ElementRef,
    /// Another element of the same window to say where it stands against. Left out: the element's
    /// content against the box drawn around it, such as a label against its button.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub to: Option<ElementRef>,
}

impl ExplainParams {
    /// Where the content of `element` stands in it, and `element` among its neighbours.
    #[must_use]
    pub const fn new(element: ElementRef) -> Self {
        Self { element, to: None }
    }

    /// Where `element` stands against `to`.
    #[must_use]
    pub const fn against(mut self, to: ElementRef) -> Self {
        self.to = Some(to);
        self
    }
}

/// Where an element stands.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LayoutReading {
    /// The frame it was read from.
    pub frame: u64,
    /// The element.
    pub element: ElementRef,
    /// The box of what it draws in the window.
    pub rect: LogicalRect,
    /// How its content stands to the box drawn around it, or the element to the other one asked
    /// about. None where nothing in the element is drawn, or nothing is drawn around it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub placed: Option<RelativePlacement>,
    /// The gaps between it and its neighbours from left to right. None where it has none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub row: Option<Spacing>,
    /// The gaps between it and its neighbours from top to bottom. None where it has none.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub column: Option<Spacing>,
}

impl LayoutReading {
    /// `element`, drawn in `rect` in the frame `frame`.
    #[must_use]
    pub const fn new(frame: u64, element: ElementRef, rect: LogicalRect) -> Self {
        Self {
            frame,
            element,
            rect,
            placed: None,
            row: None,
            column: None,
        }
    }
}

/// A render object that has a part in where something stands.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct LayoutPart {
    /// Its name on the render tree: `r12`.
    pub node: InspectHandle,
    /// Its kind: `RenderPadding`.
    pub kind: String,
    /// How it is configured, where that is not the default: `padding=left 16 right 4`. No text the
    /// application shows is in it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "String::is_empty")
    )]
    pub set: String,
    /// The line that made its widget, where the build keeps it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub made_at: Option<SourceLocation>,
}

impl LayoutPart {
    /// The most parts a distance is taken apart into: the largest, where more objects had one.
    pub const MAX_TERMS: usize = 12;
    /// The most bytes [`Self::set`] holds.
    pub const MAX_SET: usize = 160;

    /// The render object `node`, a `kind`.
    #[must_use]
    pub fn new(node: InspectHandle, kind: impl Into<String>) -> Self {
        Self {
            node,
            kind: kind.into(),
            set: String::new(),
            made_at: None,
        }
    }
}

/// How one box stands to another.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
// The name in the published schema, which a client may have read already.
#[cfg_attr(feature = "schemars", schemars(rename = "Placed"))]
pub struct RelativePlacement {
    /// What stands there: the object that draws it, or the lowest one over all of it.
    pub content: LayoutPart,
    /// Its box in the window.
    pub rect: LogicalRect,
    /// What it stands against.
    pub against: LayoutPart,
    /// The box of that.
    pub around: LogicalRect,
    /// How far inside each edge of `around` it stands; negative past that edge.
    pub insets: LogicalInsets,
    /// How far its centre is right of the other's; negative to the left.
    pub right: f64,
    /// How far its centre is below the other's; negative above.
    pub down: f64,
    /// What `right` and `down` are the sums of: a part for each object that moved it, the
    /// [`LayoutPart::MAX_TERMS`] largest.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Vec::is_empty")
    )]
    pub shifts: Vec<Shift>,
    /// For a text, how far below the middle of its lines the middle of its letters is, from the
    /// capitals to the baseline: what `down` is off by to the eye.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub letters_below: Option<f64>,
}

impl RelativePlacement {
    /// `content` in `rect`, against `against` in `around`, with no word of who put it there.
    #[must_use]
    pub fn new(
        (content, rect): (LayoutPart, LogicalRect),
        (against, around): (LayoutPart, LogicalRect),
    ) -> Self {
        let insets = LogicalInsets::new(
            rect.y - around.y,
            around.x + around.width - rect.x - rect.width,
            around.y + around.height - rect.y - rect.height,
            rect.x - around.x,
        );
        Self {
            right: (insets.left - insets.right) / 2.0,
            down: (insets.top - insets.bottom) / 2.0,
            content,
            rect,
            against,
            around,
            insets,
            shifts: Vec::new(),
            letters_below: None,
        }
    }

    /// Whether it stands in the centre of the other to the eye: within half a pixel to the sides, and
    /// up and down by its lines or by its letters ([`Self::letters_below`]), whichever a person
    /// centred it by.
    #[must_use]
    pub fn is_centred(&self) -> bool {
        let letters = self.down + self.letters_below.unwrap_or(0.0);
        self.right.abs() <= SAME && self.down.abs().min(letters.abs()) <= SAME
    }
}

/// A part of how far something is off a centre, and who made it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Shift {
    /// The object that put what it holds there.
    pub by: LayoutPart,
    /// How far to the right.
    pub right: f64,
    /// How far down.
    pub down: f64,
}

impl Shift {
    /// `by` moved what it holds `right` and `down`.
    #[must_use]
    pub const fn new(by: LayoutPart, right: f64, down: f64) -> Self {
        Self { by, right, down }
    }
}

/// Neighbours in a line and the gaps between them, at most eight of them on either side of the
/// element.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Spacing {
    /// The object that holds them.
    pub parent: LayoutPart,
    /// The gaps in order.
    pub gaps: Vec<Gap>,
    /// How many of the gaps are before the element.
    pub at: u32,
    /// The size more than half of the gaps have, within half a pixel. None where no size does.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub usual: Option<f64>,
}

impl Spacing {
    /// `gaps` between what `parent` holds, `at` of them before the element.
    #[must_use]
    pub const fn new(parent: LayoutPart, gaps: Vec<Gap>, at: u32, usual: Option<f64>) -> Self {
        Self {
            parent,
            gaps,
            at,
            usual,
        }
    }

    /// Whether every gap is alike to the eye: none is more than half a pixel larger than another.
    #[must_use]
    pub fn is_even(&self) -> bool {
        let sizes = || self.gaps.iter().map(|gap| gap.size);
        let least = sizes().fold(f64::INFINITY, f64::min);
        sizes().all(|size| size - least <= SAME)
    }

    /// The gaps that differ to the eye from the usual one, with their places; all of them where no
    /// size is the usual one.
    pub fn odd(&self) -> impl Iterator<Item = (usize, &Gap)> {
        let usual = self.usual;
        self.gaps
            .iter()
            .enumerate()
            .filter(move |(_, gap)| usual.is_none_or(|usual| (gap.size - usual).abs() > SAME))
    }
}

/// What stands between two neighbours.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Gap {
    /// The neighbour before it, where an element names it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub after: Option<ElementRef>,
    /// The neighbour behind it, where an element names it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub before: Option<ElementRef>,
    /// How far apart the two are drawn; negative where one lies over the other.
    pub size: f64,
    /// What `size` is the sum of: a part for each object that keeps some of it, the
    /// [`LayoutPart::MAX_TERMS`] largest.
    pub parts: Vec<GapPart>,
}

impl Gap {
    /// `size` pixels, kept by `parts`.
    #[must_use]
    pub const fn new(size: f64, parts: Vec<GapPart>) -> Self {
        Self {
            after: None,
            before: None,
            size,
            parts,
        }
    }
}

/// A part of a gap, and who made it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct GapPart {
    /// The object that keeps the space.
    pub by: LayoutPart,
    /// How much.
    pub size: f64,
}

impl GapPart {
    /// `by` keeps `size` pixels.
    #[must_use]
    pub const fn new(by: LayoutPart, size: f64) -> Self {
        Self { by, size }
    }
}
