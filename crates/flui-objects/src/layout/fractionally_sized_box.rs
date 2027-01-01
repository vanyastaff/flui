//! `RenderFractionallySizedBox`: one child as large as a fraction of the room.

use flui_foundation::geometry::{Axis, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, KidsOf, LayoutContext, Limit, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

use super::shifted_box::aligned_offset;

/// A non-negative fraction used as a sizing factor.
///
/// `0.0` means "collapse this axis", `1.0` means "match the parent",
/// `2.0` would mean "twice the parent" — values above 1.0 are accepted
/// because that's how `FractionallySizedBox` is used in practice with the
/// overflow flag implicit to the parent layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FractionFactor(f64);

impl FractionFactor {
    /// 0.0 — collapse.
    pub const ZERO: Self = Self(0.0);
    /// 0.5 — half of the parent.
    pub const HALF: Self = Self(0.5);
    /// 1.0 — match the parent.
    pub const FULL: Self = Self(1.0);

    /// Creates a non-negative, finite fraction factor.
    ///
    /// Returns `None` for negative, NaN, or infinite inputs.
    #[must_use]
    pub fn try_new(value: f64) -> Option<Self> {
        if value.is_finite() && value >= 0.0 {
            Some(Self(value))
        } else {
            None
        }
    }

    /// Creates a fraction factor without validation (debug-asserted).
    #[must_use]
    pub const fn new_unchecked(value: f64) -> Self {
        debug_assert!(value.is_finite() && value >= 0.0, "invalid fraction factor");
        Self(value)
    }

    /// Returns the underlying f64 value.
    #[inline]
    #[must_use]
    pub const fn value(self) -> f64 {
        self.0
    }
}

impl From<FractionFactor> for f64 {
    fn from(value: FractionFactor) -> Self {
        value.0
    }
}

/// A render object that gives its child a fraction of the room, and places it at an [`Alignment`]
/// of the box.
///
/// Along an axis with a factor the child is as large as the end of the room times the factor, or
/// its lower bound times the factor where it is open. Along an axis without one it is given the
/// room as it is. The box is as large as its child, as far as the room allows.
///
/// # Example
///
/// ```
/// use flui_objects::{FractionFactor, RenderFractionallySizedBox};
/// use flui_painting::Alignment;
///
/// // The child is half as wide and three quarters as high as the room, at the top in the middle.
/// let node = RenderFractionallySizedBox::new()
///     .with_width_factor(FractionFactor::HALF)
///     .with_height_factor(FractionFactor::try_new(0.75).expect("0.75 is a valid factor"))
///     .with_alignment(Alignment::TOP_CENTER);
/// assert_eq!(node.width_factor(), Some(FractionFactor::HALF));
/// assert_eq!(node.alignment(), Alignment::TOP_CENTER);
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderFractionallySizedBox {
    #[affects(layout)]
    width_factor: Option<FractionFactor>,
    #[affects(layout)]
    height_factor: Option<FractionFactor>,
    #[affects(layout)]
    alignment: Alignment,
}

impl RenderFractionallySizedBox {
    /// A box with no factors, that centers its child.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            width_factor: None,
            height_factor: None,
            alignment: Alignment::CENTER,
        }
    }

    /// Gives the child `factor` of the width.
    #[must_use]
    pub const fn with_width_factor(mut self, factor: FractionFactor) -> Self {
        self.width_factor = Some(factor);
        self
    }

    /// Gives the child `factor` of the height.
    #[must_use]
    pub const fn with_height_factor(mut self, factor: FractionFactor) -> Self {
        self.height_factor = Some(factor);
        self
    }

    /// Places the child at `alignment`.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// The fraction of the width the child has, or `None` where it is given the room as it is.
    #[must_use]
    pub const fn width_factor(&self) -> Option<FractionFactor> {
        self.width_factor
    }

    /// The fraction of the height the child has, or `None` where it is given the room as it is.
    #[must_use]
    pub const fn height_factor(&self) -> Option<FractionFactor> {
        self.height_factor
    }

    /// Where the child is placed.
    #[must_use]
    pub const fn alignment(&self) -> Alignment {
        self.alignment
    }

    /// What is left of `room` for the child.
    fn share_of(&self, room: Room) -> Room {
        [
            (Axis::Horizontal, self.width_factor),
            (Axis::Vertical, self.height_factor),
        ]
        .into_iter()
        .fold(room, |share, (axis, factor)| {
            let Some(factor) = factor.map(FractionFactor::value) else {
                return share;
            };
            let whole = match room.limit(axis) {
                Limit::At(most) => most,
                // A question about the content along the other axis has no lower bound to go by.
                Limit::Open if room.is_content() && factor > 0.0 => return share,
                Limit::Open => room.least(axis),
                Limit::Content(_) => return share,
            };
            let extent = (whole * factor).min(f64::MAX);
            share.give(axis, extent..=extent)
        })
    }

    /// The box around a child of the size `content`: along an axis the room asks about, the extent
    /// of which the content is the fraction.
    fn size_around(&self, content: Size, room: Room) -> Size {
        let along = |axis, content: f64, factor: Option<FractionFactor>| match factor {
            Some(factor) if room.asks(axis).is_some() => {
                // A child given none of the box asks for none of it.
                if factor == FractionFactor::ZERO {
                    0.0
                } else {
                    (content / factor.value()).min(f64::MAX)
                }
            }
            _ => content,
        };
        room.clamp(Size::new(
            along(Axis::Horizontal, content.width, self.width_factor),
            along(Axis::Vertical, content.height, self.height_factor),
        ))
    }
}

impl Default for RenderFractionallySizedBox {
    fn default() -> Self {
        Self::new()
    }
}

impl Inspect for RenderFractionallySizedBox {
    fn kind(&self) -> &'static str {
        "RenderFractionallySizedBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field(
            "width_factor",
            &self.width_factor.map(FractionFactor::value),
        );
        out.field(
            "height_factor",
            &self.height_factor.map(FractionFactor::value),
        );
        out.field("alignment", &self.alignment).unit(Unit::Fraction);
    }
}

impl Render for RenderFractionallySizedBox {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderFractionallySizedBox {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let share = self.share_of(room);
        let Some(child) = child else {
            return Ok(self.size_around(share.clamp(Size::ZERO), room));
        };
        let child = child.layout(share)?;
        let content = child.size();
        let size = self.size_around(content, room);
        child.place(aligned_offset(self.alignment, size, content));
        Ok(size)
    }
}
