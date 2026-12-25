//! `RenderHitSlop`: a wrapper whose hit area extends past its
//! bounds, as React Native's `hitSlop` does for a view.
//!
//! The area is the box grown by `slop` on each side, then grown further,
//! centred on the box, to at least the minimum target on each axis. Layout,
//! paint and semantics geometry are the child's: only hit-testing reads the
//! area.
//!
//! The object does not take hits in its area itself. It reports the area
//! through `Hooks::hit_area`, and `PipelineOwner::hit_test` resolves
//! it after the visual walk (flui-rendering ARCHITECTURE.md, "Expanded hit
//! areas are resolved after the visual walk").

use flui_foundation::geometry::{EdgeInsets, Point, Rect, Size};
use flui_interaction::events::PointerKind;
use flui_interaction::gesture::GestureSettingsProvider;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};

/// Where a [`RenderHitSlop`] reads its minimum target side.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum MinTarget {
    /// An authored length in logical pixels.
    Fixed(f64),
    /// The provider's current `GestureSettings::min_target` for the pointer
    /// kind asking, read on every hit test, so a live host update applies
    /// without a rebuild and a mouse and a finger each get their own.
    Settings(GestureSettingsProvider),
}

impl MinTarget {
    /// The current length for a pointer of `kind`, with a negative or
    /// non-finite one counted as zero.
    #[must_use]
    pub fn resolve(&self, kind: PointerKind) -> f64 {
        admitted_length(match self {
            Self::Fixed(length) => *length,
            Self::Settings(provider) => provider.min_target_for(kind),
        })
    }
}

impl From<f64> for MinTarget {
    fn from(length: f64) -> Self {
        Self::Fixed(length)
    }
}

impl From<GestureSettingsProvider> for MinTarget {
    fn from(provider: GestureSettingsProvider) -> Self {
        Self::Settings(provider)
    }
}

/// A render object whose child is hittable within an expanded area.
///
/// Every hit test reads the area afresh, so a change of it marks nothing.
#[derive(Debug, RenderConfig)]
pub struct RenderHitSlop {
    #[affects(none)]
    slop: EdgeInsets,
    #[affects(none)]
    min_target: MinTarget,
}

impl RenderHitSlop {
    /// Creates a wrapper whose hit area is its box grown by `slop`, and at
    /// least `min_target` logical pixels on each axis.
    ///
    /// A negative, NaN or infinite inset or minimum counts as zero: the area
    /// never shrinks below the box.
    #[must_use]
    pub fn new(slop: EdgeInsets, min_target: impl Into<MinTarget>) -> Self {
        Self {
            slop: admitted_insets(slop),
            min_target: min_target.into(),
        }
    }

    /// The hit area for a box of `size`, in local coordinates, as a pointer of
    /// `kind` sees it.
    #[must_use]
    fn area(&self, size: Size, kind: PointerKind) -> Rect {
        let min_target = self.min_target.resolve(kind);
        let grow = |extent: f64, before: f64, after: f64| {
            let shortfall = (min_target - (extent + before + after)).max(0.0) * 0.5;
            (before + shortfall, after + shortfall)
        };
        let (left, right) = grow(size.width, self.slop.left, self.slop.right);
        let (top, bottom) = grow(size.height, self.slop.top, self.slop.bottom);
        Rect::from_ltrb(-left, -top, size.width + right, size.height + bottom)
    }
}

fn admitted_length(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn admitted_insets(insets: EdgeInsets) -> EdgeInsets {
    EdgeInsets::new(
        admitted_length(insets.top),
        admitted_length(insets.right),
        admitted_length(insets.bottom),
        admitted_length(insets.left),
    )
}

impl flui_foundation::inspect::Inspect for RenderHitSlop {
    fn kind(&self) -> &'static str {
        "RenderHitSlop"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("slop", &self.slop)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
        match &self.min_target {
            MinTarget::Fixed(length) => {
                out.field("min_target", &admitted_length(*length))
                    .unit(flui_foundation::inspect::Unit::LogicalPx);
            }
            MinTarget::Settings(_) => {
                for (name, kind) in [
                    ("min_target_touch", PointerKind::Touch),
                    ("min_target_mouse", PointerKind::Mouse),
                ] {
                    out.field(name, &self.min_target.resolve(kind))
                        .unit(flui_foundation::inspect::Unit::LogicalPx);
                }
            }
        }
    }
}

impl Render for RenderHitSlop {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.hit_area(|shown, kind| {
        let area = shown.node.area(shown.size, kind);
        (area != Rect::from_origin_size(Point::ZERO, shown.size)).then_some(area)
    });
}
