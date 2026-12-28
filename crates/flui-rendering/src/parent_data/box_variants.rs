//! Box protocol parent data variants - Specialized types for container layouts.

use std::hash::{Hash, Hasher};

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, canonical_bits_f64};

use super::ParentData;

// ============================================================================
// FLEX PARENT DATA
// ============================================================================

/// Parent data for flex layouts (Row, Column).
///
/// Stores flex factor and fit mode for flexible children.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FlexParentData {
    /// Offset from parent's top-left corner.
    pub offset: Offset,

    /// Flex factor (how much space to take relative to siblings).
    ///
    /// - `None` = inflexible (use intrinsic size)
    /// - `Some(n)` = flexible with factor n
    pub flex: Option<i32>,

    /// How to fit child in allocated space.
    pub fit: FlexFit,
}

/// How flexible child should fit in allocated space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a flex child fits loosely or tightly"
)]
pub enum FlexFit {
    /// Child can be smaller than allocated space.
    Loose,

    /// Child must fill allocated space.
    Tight,
}

impl FlexParentData {
    /// Create with offset and flex settings.
    #[must_use]
    pub const fn new(offset: Offset, flex: Option<i32>, fit: FlexFit) -> Self {
        Self { offset, flex, fit }
    }

    /// Create inflexible (no flex factor).
    #[must_use]
    pub const fn inflexible() -> Self {
        Self::new(Offset::ZERO, None, FlexFit::Loose)
    }

    /// Create flexible with factor.
    #[must_use]
    pub const fn flexible(flex: i32) -> Self {
        Self::new(Offset::ZERO, Some(flex), FlexFit::Tight)
    }

    /// Builder: set flex factor.
    #[must_use]
    pub const fn with_flex(mut self, flex: Option<i32>) -> Self {
        self.flex = flex;
        self
    }

    /// Builder: set fit mode.
    #[must_use]
    pub const fn with_fit(mut self, fit: FlexFit) -> Self {
        self.fit = fit;
        self
    }

    /// Check if child is flexible.
    #[inline]
    #[must_use]
    pub const fn is_flexible(&self) -> bool {
        self.flex.is_some()
    }

    /// Check if child is tight fit.
    #[inline]
    #[must_use]
    pub const fn is_tight(&self) -> bool {
        matches!(self.fit, FlexFit::Tight)
    }
}

impl Default for FlexParentData {
    fn default() -> Self {
        Self::inflexible()
    }
}

impl ParentData for FlexParentData {
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        // A fit applies only to a flexible child.
        if let Some(flex) = self.flex {
            out.field("parent.flex", &i64::from(flex));
            out.field("parent.fit", &self.fit);
        }
    }
}

impl Hash for FlexParentData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        canonical_bits_f64(self.offset.dx).hash(state);
        canonical_bits_f64(self.offset.dy).hash(state);
        self.flex.hash(state);
        self.fit.hash(state);
    }
}

// `PartialEq` by hand: a NaN field is the same as itself, as the canonical bits the
// `Hash` below stores make it, so a value holding NaN keeps `Eq`'s promise.
impl PartialEq for FlexParentData {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        crate::float_eq::same_offset(self.offset, other.offset)
            && self.flex == other.flex
            && self.fit == other.fit
    }
}

impl Eq for FlexParentData {}

// ============================================================================
// STACK PARENT DATA
// ============================================================================

/// A positioned stack child's horizontal insets: from the parent's physical
/// left and right edges, or from its reading edges, which the stack resolves
/// against its text direction.
///
/// A child names one pair, so physical and directional insets cannot be mixed.
#[derive(Debug, Clone, Copy, PartialEq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "insets are physical or directional, and a child names one pair"
)]
pub enum HorizontalInsets {
    /// Distances from the parent's left and right edges.
    Physical {
        /// Distance from the parent's left edge.
        left: Option<f64>,
        /// Distance from the parent's right edge.
        right: Option<f64>,
    },
    /// Distances from the parent's reading-start and reading-end edges: left
    /// and right in left-to-right text, right and left in right-to-left text.
    Directional {
        /// Distance from the parent's reading-start edge.
        start: Option<f64>,
        /// Distance from the parent's reading-end edge.
        end: Option<f64>,
    },
}

impl HorizontalInsets {
    /// No horizontal inset.
    pub const NONE: Self = Self::Physical {
        left: None,
        right: None,
    };

    /// Whether either inset of the pair is set.
    #[must_use]
    pub const fn is_set(&self) -> bool {
        match *self {
            Self::Physical { left, right } => left.is_some() || right.is_some(),
            Self::Directional { start, end } => start.is_some() || end.is_some(),
        }
    }

    /// The physical `(left, right)` insets under `text_direction`.
    #[must_use]
    pub const fn resolve(self, text_direction: TextDirection) -> (Option<f64>, Option<f64>) {
        match self {
            Self::Physical { left, right } => (left, right),
            Self::Directional { start, end } => match text_direction {
                TextDirection::Ltr => (start, end),
                TextDirection::Rtl => (end, start),
            },
        }
    }
}

impl Default for HorizontalInsets {
    fn default() -> Self {
        Self::NONE
    }
}

/// Parent data for stack layouts with absolute positioning.
///
/// Children can be positioned using combinations of:
/// - top/bottom for vertical positioning
/// - a [`HorizontalInsets`] pair, physical or directional, for horizontal
///   positioning
/// - width/height for explicit sizing
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StackParentData {
    /// Offset from parent (computed during layout).
    pub offset: Offset,

    /// Distance from parent's top edge.
    pub top: Option<f64>,

    /// Distance from parent's bottom edge.
    pub bottom: Option<f64>,

    /// Distances from the parent's horizontal edges.
    pub horizontal: HorizontalInsets,

    /// Explicit width (overrides intrinsic size).
    pub width: Option<f64>,

    /// Explicit height (overrides intrinsic size).
    pub height: Option<f64>,
}

impl StackParentData {
    /// Create with no positioning constraints.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            offset: Offset::ZERO,
            top: None,
            bottom: None,
            horizontal: HorizontalInsets::NONE,
            width: None,
            height: None,
        }
    }

    /// Builder: set top position.
    #[must_use]
    pub const fn with_top(mut self, top: f64) -> Self {
        self.top = Some(top);
        self
    }

    /// Builder: set the physical right position, keeping a physical left one.
    /// Directional insets set before are replaced by the physical pair.
    #[must_use]
    pub const fn with_right(mut self, right: f64) -> Self {
        let left = match self.horizontal {
            HorizontalInsets::Physical { left, .. } => left,
            HorizontalInsets::Directional { .. } => None,
        };
        self.horizontal = HorizontalInsets::Physical {
            left,
            right: Some(right),
        };
        self
    }

    /// Builder: set bottom position.
    #[must_use]
    pub const fn with_bottom(mut self, bottom: f64) -> Self {
        self.bottom = Some(bottom);
        self
    }

    /// Builder: set the physical left position, keeping a physical right one.
    /// Directional insets set before are replaced by the physical pair.
    #[must_use]
    pub const fn with_left(mut self, left: f64) -> Self {
        let right = match self.horizontal {
            HorizontalInsets::Physical { right, .. } => right,
            HorizontalInsets::Directional { .. } => None,
        };
        self.horizontal = HorizontalInsets::Physical {
            left: Some(left),
            right,
        };
        self
    }

    /// Builder: set both horizontal insets, physical or directional.
    #[must_use]
    pub const fn with_horizontal(mut self, horizontal: HorizontalInsets) -> Self {
        self.horizontal = horizontal;
        self
    }

    /// Builder: set width.
    #[must_use]
    pub const fn with_width(mut self, width: f64) -> Self {
        self.width = Some(width);
        self
    }

    /// Builder: set height.
    #[must_use]
    pub const fn with_height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    /// Check if child is positioned: top, bottom, a horizontal inset,
    /// **width or height** set. An explicit `width` or
    /// `height` alone makes the child positioned — it is excluded from stack
    /// sizing and sized/aligned by `PositionedSpec::child_constraints` /
    /// `child_offset`, which already handle the no-anchor width/height-only
    /// case.
    #[must_use]
    pub const fn is_positioned(&self) -> bool {
        self.top.is_some()
            || self.bottom.is_some()
            || self.horizontal.is_set()
            || self.width.is_some()
            || self.height.is_some()
    }
}

impl Default for StackParentData {
    fn default() -> Self {
        Self::new()
    }
}

impl ParentData for StackParentData {
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let mut set = |name: &'static str, value: Option<f64>| {
            if let Some(value) = value {
                out.field(name, &value)
                    .unit(flui_foundation::inspect::Unit::LogicalPx);
            }
        };
        set("parent.top", self.top);
        set("parent.bottom", self.bottom);
        match self.horizontal {
            HorizontalInsets::Physical { left, right } => {
                set("parent.left", left);
                set("parent.right", right);
            }
            HorizontalInsets::Directional { start, end } => {
                set("parent.start", start);
                set("parent.end", end);
            }
        }
        set("parent.width", self.width);
        set("parent.height", self.height);
    }
}

impl Hash for StackParentData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        canonical_bits_f64(self.offset.dx).hash(state);
        canonical_bits_f64(self.offset.dy).hash(state);

        // Hash Option<f64> values
        let hash_opt_f32 = |value: Option<f64>, state: &mut H| match value {
            Some(v) => {
                true.hash(state);
                canonical_bits_f64(v).hash(state);
            }
            None => false.hash(state),
        };

        hash_opt_f32(self.top, state);
        hash_opt_f32(self.bottom, state);
        let (directional, first, second) = match self.horizontal {
            HorizontalInsets::Physical { left, right } => (false, left, right),
            HorizontalInsets::Directional { start, end } => (true, start, end),
        };
        directional.hash(state);
        hash_opt_f32(first, state);
        hash_opt_f32(second, state);
        hash_opt_f32(self.width, state);
        hash_opt_f32(self.height, state);
    }
}

// `PartialEq` by hand: a NaN field is the same as itself, as the canonical bits the
// `Hash` below stores make it, so a value holding NaN keeps `Eq`'s promise.
impl PartialEq for StackParentData {
    fn eq(&self, other: &Self) -> bool {
        use crate::float_eq::{same_offset, same_opt};
        let same_insets = match (self.horizontal, other.horizontal) {
            (
                HorizontalInsets::Physical { left, right },
                HorizontalInsets::Physical {
                    left: other_left,
                    right: other_right,
                },
            ) => same_opt(left, other_left) && same_opt(right, other_right),
            (
                HorizontalInsets::Directional { start, end },
                HorizontalInsets::Directional {
                    start: other_start,
                    end: other_end,
                },
            ) => same_opt(start, other_start) && same_opt(end, other_end),
            _ => false,
        };
        same_offset(self.offset, other.offset)
            && same_opt(self.top, other.top)
            && same_opt(self.bottom, other.bottom)
            && same_insets
            && same_opt(self.width, other.width)
            && same_opt(self.height, other.height)
    }
}

impl Eq for StackParentData {}

// ============================================================================
// MULTI CHILD LAYOUT PARENT DATA
// ============================================================================

/// Parent data for custom multi-child layouts with IDs.
///
/// Allows identifying children by arbitrary IDs for custom layout algorithms.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct MultiChildLayoutParentData {
    /// Offset from parent.
    pub offset: Offset,

    /// Optional ID for this child (for custom layout algorithms).
    pub id: Option<String>,
}

impl MultiChildLayoutParentData {
    /// Create with optional ID.
    #[must_use]
    pub const fn new(offset: Offset, id: Option<String>) -> Self {
        Self { offset, id }
    }

    /// Create at origin with no ID.
    #[must_use]
    pub const fn zero() -> Self {
        Self {
            offset: Offset::ZERO,
            id: None,
        }
    }

    /// Builder: set ID.
    #[must_use]
    pub fn with_id(mut self, id: String) -> Self {
        self.id = Some(id);
        self
    }
}

impl Default for MultiChildLayoutParentData {
    fn default() -> Self {
        Self::zero()
    }
}

impl ParentData for MultiChildLayoutParentData {
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        if let Some(id) = &self.id {
            out.field("parent.id", id.as_str());
        }
    }
}

impl Hash for MultiChildLayoutParentData {
    fn hash<H: Hasher>(&self, state: &mut H) {
        canonical_bits_f64(self.offset.dx).hash(state);
        canonical_bits_f64(self.offset.dy).hash(state);
        self.id.hash(state);
    }
}

// ============================================================================
// TESTS
// ============================================================================
