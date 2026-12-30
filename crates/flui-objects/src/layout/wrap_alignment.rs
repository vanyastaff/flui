//! Wrap layout types

/// How children within a run should be placed in the main axis of a
/// `Wrap` layout.
///
/// Applies to each run (line) independently.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, flui_foundation::inspect::Inspect)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum WrapAlignment {
    /// Place children at the start of each run (the default).
    #[default]
    Start,

    /// Place children at the end of each run.
    End,

    /// Place children in the center of each run.
    Center,

    /// Place children with equal space between them in each run.
    ///
    /// The first child is at the start, the last child is at the end.
    SpaceBetween,

    /// Place children with equal space around them in each run.
    ///
    /// Half-sized spaces at the start and end.
    SpaceAround,

    /// Place children with equal space between them and at edges.
    SpaceEvenly,
}

impl WrapAlignment {
    /// Returns `true` for the space-distributing variants
    /// (`SpaceBetween`, `SpaceAround`, `SpaceEvenly`).
    #[must_use]
    #[inline]
    pub const fn uses_spacing(&self) -> bool {
        matches!(
            self,
            WrapAlignment::SpaceBetween | WrapAlignment::SpaceAround | WrapAlignment::SpaceEvenly
        )
    }

    /// The room before the first of `count` children, in the order they are put in, and the one from
    /// the end of a child to the next, where they leave `free` beside a spacing of `spacing`.
    /// `from_far` says that the axis begins at the far edge, though they are put from the near one on.
    pub(super) fn share(self, free: f64, spacing: f64, count: usize, from_far: bool) -> (f64, f64) {
        let (before, between) = match self {
            // One child has nobody to share the room with, and stands at the start.
            Self::SpaceBetween if count > 1 => (0.0, free / (count - 1) as f64),
            Self::Start | Self::SpaceBetween => (if from_far { free } else { 0.0 }, 0.0),
            Self::End => (if from_far { 0.0 } else { free }, 0.0),
            Self::Center => (free / 2.0, 0.0),
            Self::SpaceAround => {
                let each = free / count as f64;
                (each / 2.0, each)
            }
            Self::SpaceEvenly => {
                let each = free / (count + 1) as f64;
                (each, each)
            }
        };
        (before, between + spacing)
    }

    /// Returns `true` if children are packed against a run edge
    /// (`Start` or `End`).
    #[must_use]
    #[inline]
    pub const fn is_edge_aligned(&self) -> bool {
        matches!(self, WrapAlignment::Start | WrapAlignment::End)
    }

    /// Returns `true` if this is `Center`.
    #[must_use]
    #[inline]
    pub const fn is_centered(&self) -> bool {
        matches!(self, WrapAlignment::Center)
    }
}

/// How children within a run should be aligned relative to each other
/// in the cross axis of a `Wrap` layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, flui_foundation::inspect::Inspect)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum WrapCrossAlignment {
    /// Place runs at the start of the cross axis (the default).
    #[default]
    Start,

    /// Place runs at the end of the cross axis.
    End,

    /// Place runs in the center of the cross axis.
    Center,
}

impl WrapCrossAlignment {
    /// Returns `true` if runs are packed against a cross-axis edge
    /// (`Start` or `End`).
    #[must_use]
    #[inline]
    pub const fn is_edge_aligned(&self) -> bool {
        matches!(self, WrapCrossAlignment::Start | WrapCrossAlignment::End)
    }

    /// Returns `true` if this is `Center`.
    #[must_use]
    #[inline]
    pub const fn is_centered(&self) -> bool {
        matches!(self, WrapCrossAlignment::Center)
    }
}
