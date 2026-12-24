//! `RenderBackdropFilter` — filters whatever was already painted behind a
//! single child before painting that child on top.
//!
//! # Scope
//!
//! The surface is `filter: ImageFilter`, `blend_mode: BlendMode`,
//! `enabled: bool` and an optional [`BackdropGroupKey`]: filters of one group
//! on one compositing surface sample a single shared backdrop (ADR-0230). The
//! filter is in this object's space; nothing in it depends on the child's
//! layout.
//!
//! # Rust-native shape
//!
//! Not shared with [`super::shader_mask::RenderShaderMask`] via a generic
//! body — see that module's doc for why the two proxy effects land in
//! the "two plain structs" bucket rather than a shared generic.
//!
//! # Engine note
//!
//! The engine records backdrop sampling in the ordered command stream and
//! runs any image filter chain a layer filter runs over one copy of the
//! backdrop (ADR-0468). What the host cannot draw, a target format outside
//! RGBA8, BGRA8 and Rgba16Float, a length that is not finite, or a kernel a
//! rotation or shear moves off the device axes, produces the typed
//! `flui_engine::Error::UnsupportedBackdropFilter` rather than silently
//! painting only the child.

use flui_foundation::Single;
use flui_foundation::geometry::Offset;
use flui_layer::BackdropGroupKey;
use flui_painting::paint::{BlendMode, ImageFilter};

use flui_rendering::{
    context::{BoxHitTestContext, PaintContext},
    parent_data::BoxParentData,
    traits::RenderBox,
};

/// A render object that filters the backdrop behind its child.
///
/// Two **independent** gates control `paint` (see [`RenderBox::paint`] below):
/// `enabled = false` bypasses the filter machinery entirely and paints
/// the child unfiltered (or nothing, if there is no child); `enabled =
/// true` with no child paints nothing at all. Collapsing these into one
/// `enabled && has_child` condition is a behavior bug — see the module
/// doc's design research citation, trap §4.4.
#[derive(Debug, Clone)]
pub struct RenderBackdropFilter {
    /// The image filter applied to the backdrop.
    filter: ImageFilter,
    /// Blend mode used when compositing the filtered backdrop with the
    /// child painted on top. Default `BlendMode::SrcOver`, **not** `Modulate`
    /// (contrast [`super::shader_mask::RenderShaderMask`]'s default).
    blend_mode: BlendMode,
    /// Gate 1 — bypasses the filter entirely when `false`. Default `true`.
    enabled: bool,
    /// Whether a child is attached (tracked for hit testing / paint /
    /// `always_needs_compositing`, mirroring `RenderClip`'s `has_child`).
    has_child: bool,
    /// The shared backdrop this filter samples, if it belongs to a group.
    group: Option<BackdropGroupKey>,
}

impl RenderBackdropFilter {
    /// Creates a backdrop filter with the given `filter`, `enabled =
    /// true`, and the default blend mode (`BlendMode::SrcOver`).
    pub fn new(filter: ImageFilter) -> Self {
        Self {
            filter,
            blend_mode: BlendMode::SrcOver,
            enabled: true,
            has_child: false,
            group: None,
        }
    }

    /// Builder: samples the backdrop shared by `group`.
    #[must_use]
    pub fn with_group(mut self, group: BackdropGroupKey) -> Self {
        self.group = Some(group);
        self
    }

    /// The shared backdrop group this filter samples, if any.
    #[inline]
    pub fn group(&self) -> Option<&BackdropGroupKey> {
        self.group.as_ref()
    }

    /// Joins, leaves or changes the shared backdrop group. Paint-only.
    pub fn set_group(
        &mut self,
        group: Option<BackdropGroupKey>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.group == group {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.group = group;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Builder: overrides the blend mode.
    #[must_use]
    pub fn with_blend_mode(mut self, blend_mode: BlendMode) -> Self {
        self.blend_mode = blend_mode;
        self
    }

    /// Builder: overrides whether the filter is enabled.
    #[must_use]
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The current image filter.
    #[inline]
    pub fn filter(&self) -> &ImageFilter {
        &self.filter
    }

    /// The current blend mode.
    #[inline]
    pub fn blend_mode(&self) -> BlendMode {
        self.blend_mode
    }

    /// Whether the filter is currently enabled.
    #[inline]
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Replaces the image filter and returns the exact pipeline impact.
    /// Paint-only — never a relayout.
    pub fn set_filter(&mut self, filter: ImageFilter) -> flui_rendering::RenderUpdateImpact {
        if self.filter == filter {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.filter = filter;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Replaces the blend mode and returns the exact pipeline impact.
    pub fn set_blend_mode(&mut self, blend_mode: BlendMode) -> flui_rendering::RenderUpdateImpact {
        if self.blend_mode == blend_mode {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.blend_mode = blend_mode;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Replaces the enabled flag and returns the exact pipeline impact.
    pub fn set_enabled(&mut self, enabled: bool) -> flui_rendering::RenderUpdateImpact {
        if self.enabled == enabled {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.enabled = enabled;
        flui_rendering::RenderUpdateImpact::PAINT
            | flui_rendering::RenderUpdateImpact::COMPOSITING_BITS
    }
}

impl flui_foundation::inspect::Inspect for RenderBackdropFilter {
    fn kind(&self) -> &'static str {
        "RenderBackdropFilter"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        use flui_foundation::inspect::{Untyped, Value};
        #[expect(
            deprecated,
            reason = "ImageFilter is a composite of blur, matrix and compose variants with no typed value"
        )]
        out.value("filter", Value::Debug(Untyped::new(&self.filter)));
        out.field("blend_mode", &self.blend_mode);
        out.field("enabled", &self.enabled).default(&true);
    }
}

impl RenderBox for RenderBackdropFilter {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    // Compositing is needed iff the filter is enabled and there is a child: data-dependent (not an
    // unconditional `true`). This trait default
    // (`false`) is live, consumed infrastructure in this pipeline (see
    // design research plan §2.7), so the override matters.
    fn always_needs_compositing(&self) -> bool {
        self.enabled && self.has_child
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        // Gate 1 — bypasses the filter machinery
        // ENTIRELY, independent of gate 2 below. A child, if present,
        // still paints unfiltered; `paint_child()` is itself a no-op
        // when there is no child.
        if !self.enabled {
            ctx.paint_child();
            return;
        }
        // Gate 2 — only reachable when enabled.
        // No child means nothing at all is painted (not even a filtered,
        // childless backdrop).
        if ctx.child_count() == 0 {
            return;
        }
        // `with_backdrop_filter` computes the LOCAL bounds rect itself
        // (`Rect::from_origin_size(Point::ZERO, ctx.size())`, matching
        // every other `with_*` scope method) and the composer shifts it
        // to global space — no manual bounds arithmetic needed here.
        ctx.with_backdrop_filter(
            self.filter.clone(),
            self.blend_mode,
            self.group.clone(),
            |ctx| {
                ctx.paint_child();
            },
        );
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        // RenderBox's trait default is LEAF-shaped (bounds check only,
        // no child recursion) — RenderBackdropFilter MUST override to
        // forward. No shape gate: the filter is purely visual, so there is
        // no hit-test restriction beyond the child's own bounds.
        if !ctx.is_within_own_size() {
            return false;
        }
        if self.has_child {
            ctx.hit_test_child_at_offset(0, Offset::ZERO)
        } else {
            false
        }
    }
}

// =============================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod enabled_compositing_tests {
    use flui_painting::paint::FilterLength;

    use super::*;

    #[test]
    fn set_enabled_reports_compositing_bits_and_gates_always_needs_compositing() {
        let mut filter = RenderBackdropFilter::new(ImageFilter::blur(FilterLength::new(4.0)));
        filter.has_child = true;
        assert!(filter.always_needs_compositing());

        assert_eq!(
            filter.set_enabled(false),
            flui_rendering::RenderUpdateImpact::PAINT
                | flui_rendering::RenderUpdateImpact::COMPOSITING_BITS
        );
        assert!(!filter.always_needs_compositing());
        assert_eq!(
            filter.set_enabled(false),
            flui_rendering::RenderUpdateImpact::NONE
        );
        assert_eq!(
            filter.set_enabled(true),
            flui_rendering::RenderUpdateImpact::PAINT
                | flui_rendering::RenderUpdateImpact::COMPOSITING_BITS
        );
        assert!(filter.always_needs_compositing());
    }
}
