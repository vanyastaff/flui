//! Render-object update invalidation contracts.

use std::ops::{BitOr, BitOrAssign};

const LAYOUT_BIT: u8 = 1 << 0;
const PAINT_BIT: u8 = 1 << 1;
const COMPOSITING_BITS_BIT: u8 = 1 << 2;
const SEMANTICS_BIT: u8 = 1 << 3;
const COMPOSITED_LAYER_UPDATE_BIT: u8 = 1 << 4;
const SEMANTICS_GEOMETRY_BIT: u8 = 1 << 5;

/// The pipeline work required after a render object's configuration changes.
///
/// The representation is intentionally opaque. Use the named constants and
/// [`union`](Self::union) (or `|`) to compose independent effects.
///
/// ```
/// use flui_rendering::RenderUpdateImpact;
///
/// let impact = RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS;
/// assert!(impact.needs_paint());
/// assert!(impact.needs_semantics_update());
/// assert!(!impact.needs_layout());
/// ```
#[must_use = "render update impacts must be applied to the PipelineOwner"]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RenderUpdateImpact(u8);

impl RenderUpdateImpact {
    /// No pipeline work is required.
    pub const NONE: Self = Self(0);
    /// Repaint the render object.
    pub const PAINT: Self = Self(PAINT_BIT);
    /// Relayout the render object; layout will schedule the resulting paint.
    pub const LAYOUT: Self = Self(LAYOUT_BIT | PAINT_BIT);
    /// Recompute compositing bits and repaint the render object.
    pub const COMPOSITING_BITS: Self = Self(COMPOSITING_BITS_BIT | PAINT_BIT);
    /// Rebuild semantics for the render object.
    pub const SEMANTICS: Self = Self(SEMANTICS_BIT);
    /// Rebuild only the layers this render object pushes, reusing the
    /// enclosing repaint boundary's retained output for everything else.
    ///
    /// Deliberately does **not** include `PAINT_BIT`, unlike
    /// [`Self::COMPOSITING_BITS`]: the point of this impact is that nothing
    /// painted. A setter that changes a layer property *and* something it
    /// paints must report `PAINT` as well, and paint then wins — see
    /// `PipelineOwner::apply_render_update_impact`, which applies the paint
    /// mark first so the weaker mark refuses itself.
    pub const COMPOSITED_LAYER_UPDATE: Self = Self(COMPOSITED_LAYER_UPDATE_BIT);
    /// Re-place the semantics of the render object's subtree: where its
    /// descendants land moved (a transform, a translation), what any node
    /// describes did not.
    ///
    /// The semantics pass then re-assembles only the semantics nodes inside
    /// the subtree, not the nearest one above it. A setter whose change can
    /// also alter a configuration reports [`Self::SEMANTICS`], which covers
    /// this one.
    pub const SEMANTICS_GEOMETRY: Self = Self(SEMANTICS_GEOMETRY_BIT);

    /// Returns whether no pipeline work is required.
    #[inline]
    #[must_use]
    pub const fn is_none(self) -> bool {
        self.0 == 0
    }

    /// Returns whether layout is required.
    #[inline]
    #[must_use]
    pub const fn needs_layout(self) -> bool {
        self.0 & LAYOUT_BIT != 0
    }

    /// Returns whether a paint is required.
    #[inline]
    #[must_use]
    pub const fn needs_paint(self) -> bool {
        self.0 & PAINT_BIT != 0
    }

    /// Returns whether compositing bits must be recomputed.
    #[inline]
    #[must_use]
    pub const fn needs_compositing_bits_update(self) -> bool {
        self.0 & COMPOSITING_BITS_BIT != 0
    }

    /// Returns whether only this node's own composited layers must be rebuilt.
    #[inline]
    #[must_use]
    pub const fn needs_composited_layer_update(self) -> bool {
        self.0 & COMPOSITED_LAYER_UPDATE_BIT != 0
    }

    /// Returns whether semantics must be rebuilt.
    #[inline]
    #[must_use]
    pub const fn needs_semantics_update(self) -> bool {
        self.0 & SEMANTICS_BIT != 0
    }

    /// Returns whether only where the subtree's semantics land must be
    /// recomputed. False when [`Self::needs_semantics_update`] is true, which
    /// re-describes the subtree and so covers its placement too.
    #[inline]
    #[must_use]
    pub const fn needs_semantics_geometry_update(self) -> bool {
        self.0 & SEMANTICS_GEOMETRY_BIT != 0 && !self.needs_semantics_update()
    }

    /// Combines the pipeline work required by two independent changes.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOr for RenderUpdateImpact {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self::Output {
        self.union(rhs)
    }
}

impl BitOrAssign for RenderUpdateImpact {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

#[cfg(test)]
mod tests {
    use super::RenderUpdateImpact;

    #[test]
    fn named_impacts_have_the_documented_truth_table() {
        assert_eq!(RenderUpdateImpact::LAYOUT.0, (1 << 0) | (1 << 1));
        assert_eq!(RenderUpdateImpact::PAINT.0, 1 << 1);
        assert_eq!(RenderUpdateImpact::COMPOSITING_BITS.0, (1 << 2) | (1 << 1));
        assert_eq!(RenderUpdateImpact::SEMANTICS.0, 1 << 3);
        assert_eq!(RenderUpdateImpact::COMPOSITED_LAYER_UPDATE.0, 1 << 4);
        // Stated as a LITERAL property, not as a comparison against the
        // constant: every other assertion on this bit in the workspace has the
        // shape `assert_eq!(actual, ... | COMPOSITED_LAYER_UPDATE)`, which is
        // self-referential — redefining the constant to include `PAINT_BIT`,
        // the exact regression its own doc warns against, leaves all of them
        // green. The two directions below are what actually pin the contract.
        assert!(
            !RenderUpdateImpact::COMPOSITED_LAYER_UPDATE.needs_paint(),
            "a composited-layer update must NOT imply a repaint: the whole \
             point is that nothing painted, and `apply_render_update_impact` \
             relies on it to let paint win when a setter reports both",
        );
        assert!(
            !RenderUpdateImpact::PAINT.needs_composited_layer_update(),
            "and a repaint must not claim to be one",
        );
        let cases = [
            (RenderUpdateImpact::NONE, [false, false, false, false]),
            (RenderUpdateImpact::PAINT, [false, true, false, false]),
            (RenderUpdateImpact::LAYOUT, [true, true, false, false]),
            (
                RenderUpdateImpact::COMPOSITING_BITS,
                [false, true, true, false],
            ),
            (RenderUpdateImpact::SEMANTICS, [false, false, false, true]),
            (
                RenderUpdateImpact::COMPOSITED_LAYER_UPDATE,
                [false, false, false, false],
            ),
        ];

        for (impact, expected) in cases {
            assert_eq!(
                [
                    impact.needs_layout(),
                    impact.needs_paint(),
                    impact.needs_compositing_bits_update(),
                    impact.needs_semantics_update(),
                ],
                expected,
            );
            assert_eq!(impact.is_none(), impact == RenderUpdateImpact::NONE);
        }

        let moved = RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS_GEOMETRY;
        assert!(moved.needs_semantics_geometry_update());
        assert!(!moved.needs_semantics_update());
        assert!(
            !(moved | RenderUpdateImpact::SEMANTICS).needs_semantics_geometry_update(),
            "re-describing the subtree re-places it too",
        );
    }
}
