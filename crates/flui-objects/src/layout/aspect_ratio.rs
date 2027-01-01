//! `RenderAspectRatio`: a box whose width stands in a given ratio to its height.
//!
//! The ratio is an [`AspectRatioFactor`], which holds no value that is not positive and finite.

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::RenderResult;
use flui_rendering::constraints::{BoxConstraints, Constraints};
use flui_rendering::layout::{
    BoxLayout, KidsOf, LayoutContext, Limit, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

/// A validated, positive, finite width-to-height ratio.
///
/// `AspectRatioFactor::try_new` returns `None` for non-positive or non-finite values.
/// Use [`AspectRatioFactor::new_unchecked`] in `const` contexts when the input is
/// known to be valid (`assert!`-guarded panic on debug builds).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AspectRatioFactor(f64);

impl AspectRatioFactor {
    /// Square (1:1).
    pub const SQUARE: Self = Self(1.0);

    /// 16:9 — common video / widescreen ratio.
    pub const WIDESCREEN_16_9: Self = Self(16.0 / 9.0);

    /// 4:3 — classic TV / camera ratio.
    pub const STANDARD_4_3: Self = Self(4.0 / 3.0);

    /// 3:2 — common photography ratio.
    pub const PHOTO_3_2: Self = Self(3.0 / 2.0);

    /// 21:9 — ultra-widescreen.
    pub const ULTRAWIDE_21_9: Self = Self(21.0 / 9.0);

    /// Creates an aspect ratio from a `width / height` quotient.
    ///
    /// Returns `None` if the value is `<= 0`, NaN, or infinite.
    #[must_use]
    pub fn try_new(value: f64) -> Option<Self> {
        if value.is_finite() && value > 0.0 {
            Some(Self(value))
        } else {
            None
        }
    }

    /// Creates an aspect ratio without validation.
    ///
    /// # Panics
    ///
    /// In debug builds, panics if `value` is non-positive, NaN, or infinite.
    /// In release builds the value is stored as-is (use this only when the
    /// input is a compile-time literal that has been visually validated).
    #[must_use]
    pub const fn new_unchecked(value: f64) -> Self {
        debug_assert!(value.is_finite() && value > 0.0, "invalid aspect ratio");
        Self(value)
    }

    /// Creates an aspect ratio from `width / height` of a [`Size`].
    ///
    /// Returns `None` if either dimension is non-positive or the resulting
    /// quotient is not finite.
    pub fn from_size(size: Size) -> Option<Self> {
        let w = size.width;
        let h = size.height;
        if w > 0.0 && h > 0.0 {
            Self::try_new(w / h)
        } else {
            None
        }
    }

    /// Returns the underlying `width / height` quotient.
    #[inline]
    #[must_use]
    pub const fn value(self) -> f64 {
        self.0
    }

    /// Returns the inverse `height / width` quotient.
    #[inline]
    #[must_use]
    pub fn inverse(self) -> Self {
        Self(1.0 / self.0)
    }
}

impl Default for AspectRatioFactor {
    fn default() -> Self {
        Self::SQUARE
    }
}

impl From<AspectRatioFactor> for f64 {
    fn from(value: AspectRatioFactor) -> Self {
        value.0
    }
}

/// A render object that forces its child to a specific aspect ratio.
///
/// The algorithm:
/// 1. Default to width = `constraints.max_width`, height = width / ratio.
/// 2. If width is unbounded, swap: take height = `constraints.max_height`
///    and compute width = height × ratio.
/// 3. Clamp width down if it exceeds max_width, recomputing height.
/// 4. Clamp height down if it exceeds max_height, recomputing width.
/// 5. Clamp width up if it falls below min_width, recomputing height.
/// 6. Clamp height up if it falls below min_height, recomputing width.
/// 7. Finally, [`BoxConstraints::constrain`] the result.
///
/// The order is intentional: tighter bounds win over looser ones.
///
/// # Constraints requirement
///
/// With both maxima unbounded, the box chooses the smallest ratio-preserving
/// size that covers the minimum dimensions. Zero minima therefore yield zero
/// size. An unbounded axis still has a representable upper limit of `f64::MAX`:
/// if the ratio cannot fit the minimum dimensions within that limit, finite
/// geometry and the parent's constraints take precedence over the ratio.
/// This finite sizing contract requires normalized constraints with finite
/// minimum dimensions. Infinite minima cannot admit finite geometry; their
/// minimum size is returned for the pipeline to reject as invalid geometry.
///
/// # Example
///
/// ```
/// use flui_objects::{AspectRatioFactor, RenderAspectRatio};
///
/// // 16:9 video frame.
/// let node = RenderAspectRatio::new(AspectRatioFactor::WIDESCREEN_16_9);
/// assert_eq!(node.aspect_ratio(), AspectRatioFactor::WIDESCREEN_16_9);
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderAspectRatio {
    #[affects(layout)]
    aspect_ratio: AspectRatioFactor,
}

impl RenderAspectRatio {
    /// A box of the ratio `aspect_ratio`.
    #[must_use]
    pub const fn new(aspect_ratio: AspectRatioFactor) -> Self {
        Self { aspect_ratio }
    }

    /// The ratio of the width to the height.
    #[must_use]
    pub const fn aspect_ratio(&self) -> AspectRatioFactor {
        self.aspect_ratio
    }

    /// The size the ratio gives in `room`, or `None` where only the content of the child can tell:
    /// the room asks about it, and the other axis has no end to take the ratio of.
    fn size_in(&self, room: Room) -> Option<Size> {
        if let Some(constraints) = room.constraints() {
            return Some(self.apply_aspect_ratio(constraints));
        }
        let ratio = self.aspect_ratio.value();
        match (room.limit(Axis::Horizontal), room.limit(Axis::Vertical)) {
            (Limit::At(width), _) => Some(Size::new(width, (width / ratio).min(f64::MAX))),
            (_, Limit::At(height)) => Some(Size::new((height * ratio).min(f64::MAX), height)),
            _ => None,
        }
    }

    /// Computes the size implied by the aspect ratio for the given
    /// constraints.
    fn apply_aspect_ratio(&self, constraints: BoxConstraints) -> Size {
        let ratio = self.aspect_ratio.value();
        if !ratio.is_finite() || ratio <= 0.0 {
            tracing::warn!(
                ratio,
                "RenderAspectRatio: invalid ratio; using minimum size"
            );
            return constraints.smallest();
        }

        // Normalized constraints can still force an infinite dimension. No
        // finite answer satisfies them; preserve the minimum for the pipeline's
        // typed geometry rejection instead of constructing an inverted range.
        if !constraints.min_width.is_finite() || !constraints.min_height.is_finite() {
            return constraints.smallest();
        }

        // Infinity admits any finite length, but not an infinite layout output.
        // Clamp intermediate overflow against the representable range as well
        // as the parent's bounds before returning geometry.
        let finite_constraints = BoxConstraints::new(
            constraints.min_width,
            constraints.max_width.min(f64::MAX),
            constraints.min_height,
            constraints.max_height.min(f64::MAX),
        );
        if !constraints.has_bounded_width() && !constraints.has_bounded_height() {
            let mut width = constraints.min_width;
            let mut height = width / ratio;
            if height < constraints.min_height {
                height = constraints.min_height;
                width = height * ratio;
            }
            return finite_constraints.constrain(Size::new(width, height));
        }

        // Tight constraints — the size is fully determined; the ratio is
        // honoured by the parent before we get here.
        if constraints.is_tight() {
            return constraints.smallest();
        }

        let mut width = constraints.max_width;
        let mut height: f64;

        if width.is_finite() {
            height = width / ratio;
        } else {
            height = constraints.max_height;
            width = height * ratio;
        }

        // Bias toward inflexibility: check tighter bounds first.
        if width > finite_constraints.max_width {
            width = finite_constraints.max_width;
            height = width / ratio;
        }
        if height > finite_constraints.max_height {
            height = finite_constraints.max_height;
            width = height * ratio;
        }
        if width < constraints.min_width {
            width = constraints.min_width;
            height = width / ratio;
        }
        if height < constraints.min_height {
            height = constraints.min_height;
            width = height * ratio;
        }

        finite_constraints.constrain(Size::new(width, height))
    }
}

impl Inspect for RenderAspectRatio {
    fn kind(&self) -> &'static str {
        "RenderAspectRatio"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("aspect_ratio", &self.aspect_ratio.value());
    }
}

impl Render for RenderAspectRatio {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderAspectRatio {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let size = self.size_in(room);
        let Some(child) = child else {
            return Ok(size.unwrap_or_else(|| room.clamp(Size::ZERO)));
        };
        let child = child.layout(size.map_or(room, Room::tight))?;
        let size = size.unwrap_or_else(|| child.size());
        child.place(Offset::ZERO);
        Ok(size)
    }
}
