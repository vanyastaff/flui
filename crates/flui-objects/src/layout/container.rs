//! `RenderContainer` — margin, constraints, decoration, padding, alignment and
//! a transform folded into one render object.
//!
//! The alternative is a conditional widget stack: from the child outward,
//! `Align` → `Padding` → `ColoredBox` → `DecoratedBox` → `ConstrainedBox` →
//! `Padding` (margin) → `Transform`, each layer present only while its
//! property is set. This object
//! reproduces that stack's observable geometry — layout, paint order, hit
//! testing, intrinsics and baselines — in a single node.
//!
//! Two things follow from collapsing the stack, and both are the point of it:
//!
//! * **The child's slot is structurally stable.** In the conditional stack an
//!   option that turns on or off inserts or removes a level between the parent
//!   and the child, so reconciliation diverges at that level and every element
//!   below it — including an unkeyed stateful child — is rebuilt from scratch.
//!   Here the options are *fields*, so no element moves and no state is lost.
//! * **Node count depends on whether there is a child.** With a child,
//!   the stack costs zero extra nodes at identity (no options set —
//!   the widget passes the child straight through) and exactly one extra
//!   node per option set below that: a single option (say, just `padding`)
//!   built exactly one `RenderPadding` there too, so folding into
//!   `RenderContainer` is a wash on count at one option and only wins from
//!   two up. **Childless, the stack is never free**: `build` reaches for a
//!   two-node placeholder (`LimitedBox` + `ConstrainedBox`) even with no
//!   option set at all (`Container()`), so the collapse already wins there;
//!   the only childless tie is a *tight* effective constraint — both `width`
//!   and `height` set, or an explicit tight `constraints` — which suppresses
//!   the placeholder and leaves a single `ConstrainedBox` against
//!   this one node. A lone `width` does not qualify: `BoxConstraints::is_tight`
//!   requires both axes, so that case still takes the placeholder and costs
//!   three. Every other childless option —
//!   color, padding, decoration, an alignment paired with a fixed size —
//!   only grows the stack's node count further.
//! * **The collapsed node is heavier in every configuration**, identity
//!   included: `RenderContainer` carries every field — alignment, padding,
//!   margin, color, decoration, additional constraints, transform, plus the
//!   committed child offset/size/baselines — whether or not that option is
//!   set, against whichever single-purpose object (`RenderPadding`,
//!   `RenderDecoratedBox`, …) the stack would have used instead. Node count
//!   and node weight move in opposite directions here; the reason for the
//!   collapse is the stable child slot above, not a lighter or fewer-node
//!   tree.
//!
//! See `crates/flui-widgets/ARCHITECTURE.md`, "`Container` is one render object, not a
//! conditional widget stack".

use std::sync::Arc;

use flui_foundation::Single;
use flui_foundation::geometry::{DevicePixelRatio, EdgeInsets, Matrix4, Offset, Point, Rect, Size};
use flui_layer::{ColorTrack, TrackTime};
use flui_painting::Alignment;
use flui_painting::styling::BoxDecoration;
use flui_painting::styling::Color;
use flui_painting::{paint::Paint, styling::DecorationPaintOptions};

use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::BoxParentData,
    traits::{Motion, PaintEffects, RenderBox, TextBaseline},
};

use crate::decoration_paint::paint_decoration;
use crate::layout::align::positioned_box_size;
use crate::layout::transform::{
    matrix_collapses, offset_of_unlayered, paint_transform, transform_owns_layer,
};

/// A render object that composes `Container`'s optional layers in one node.
///
/// Every option defaults to "absent", which reproduces the stack that omits
/// the corresponding layer: no padding inset, no additional constraints, no
/// alignment, no background, and no transform. `margin` alone stays a plain
/// `EdgeInsets` rather than `Option<EdgeInsets>`: unlike `padding`, whether
/// its own `Padding(margin)` level exists in the stack never changes what a
/// hit-test gates on (that level's box always coincides with this node's own
/// outer `ctx.own_size()`, already checked unconditionally), so there is
/// nothing an `Option` would let a caller distinguish.
#[derive(Debug, Clone, Default)]
pub struct RenderContainer {
    alignment: Option<Alignment>,
    /// The child's inset from the decorated area, or `None` if never set.
    ///
    /// This is `Option`, not a plain `EdgeInsets` defaulting to zero,
    /// because the stack this collapses inserts a `Padding` level only
    /// when `padding` or a decoration's own padding (its border's resolved
    /// widths, folded in by layout) is set; an explicit
    /// zero inset still gets a (zero-inset) level, but an absent `padding`
    /// gets none at all.
    /// That absence is observable in hit-testing: a level, even a zero-inset
    /// one, gates on its own box (`is_within_own_size`) before descending;
    /// no level gates on nothing. See [`hit_test`](RenderBox::hit_test).
    padding: Option<EdgeInsets>,
    margin: EdgeInsets,
    color: Option<Color>,
    /// The track that draws the colour's way to `color`, and whether it has been drawn to its end.
    color_track: Option<(ColorTrack, bool)>,
    /// Shared with the `flui_widgets::Container` view that set it through
    /// [`set_shared_decoration`](Self::set_shared_decoration): the element keeps that view, so
    /// the decoration is held once, not once in the view and again here.
    decoration: Option<Arc<BoxDecoration>>,
    additional_constraints: Option<BoxConstraints>,
    /// Boxed: most containers have no transform, and a [`Matrix4`] inline would add 128 bytes
    /// to every one. A change of value writes into the box it has.
    transform: Option<Box<Matrix4>>,
    /// Whether a run or a gesture is changing `transform`; `AtRest` until
    /// [`set_transform_motion`](Self::set_transform_motion) says otherwise
    /// (ADR-0425 §2).
    transform_motion: Motion,

    has_child: bool,
    /// The child's top-left within this box, committed by the last layout.
    child_offset: Offset,
    /// Extent of the decorated area — the box inside the margin — from the
    /// last layout. This is the `DecoratedBox`/`ColoredBox` level's own size
    /// in the stack this collapses.
    inner_size: Size,
    /// Extent of the `Align` level's own box — the content area (inside the
    /// margin AND the padding) — from the last layout. Only meaningful when
    /// [`alignment`](Self::alignment) is `Some`: that is the only condition
    /// under which the stack this collapses inserts an `Align` level at all,
    /// and [`hit_test`](RenderBox::hit_test) gates on this box only then.
    content_size: Size,
    /// Child baselines captured during layout, indexed by [`TextBaseline`]
    /// (0 = alphabetic, 1 = ideographic).
    child_baselines: [Option<f64>; 2],
    /// The inset of the content from the decorated area that the last layout used: `padding`
    /// plus what of the decoration border lies inside the box ([`Self::padding_at`]).
    layout_padding: EdgeInsets,
}

impl RenderContainer {
    /// An unconfigured container: no insets, constraints, chrome or transform.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the alignment applied to the child, if any.
    pub fn alignment(&self) -> Option<Alignment> {
        self.alignment
    }

    /// Returns the inner padding, if set.
    pub fn padding(&self) -> Option<EdgeInsets> {
        self.padding
    }

    /// The inset of the content from the decorated area: `padding`, zero when unset, plus the
    /// part of the decoration border inside the box at the ratio `ratio` answers (ADR-0425 §5), so
    /// the child meets the inner edge of the band `paint` draws. `ratio` is asked only when the
    /// decoration has a border, so a container without one is not laid out again when the
    /// ratio changes. Layout geometry does not depend on whether `padding` was ever set; only
    /// [`hit_test`](RenderBox::hit_test) does.
    fn padding_at(&self, ratio: impl FnOnce() -> DevicePixelRatio) -> EdgeInsets {
        let padding = self.padding.unwrap_or_default();
        match self
            .decoration
            .as_ref()
            .and_then(|decoration| decoration.border)
        {
            Some(border) => padding + border.resolve(ratio()).insets(),
            None => padding,
        }
    }

    /// Returns the outer margin.
    pub fn margin(&self) -> EdgeInsets {
        self.margin
    }

    /// Returns the background color, if any.
    pub fn color(&self) -> Option<Color> {
        self.color
    }

    /// Returns the decoration, if any.
    pub fn decoration(&self) -> Option<&BoxDecoration> {
        self.decoration.as_deref()
    }

    /// Returns the additional constraints, if any.
    pub fn additional_constraints(&self) -> Option<BoxConstraints> {
        self.additional_constraints
    }

    /// Returns the paint transform, if any.
    pub fn transform(&self) -> Option<Matrix4> {
        self.transform.as_deref().copied()
    }

    /// Sets the alignment applied to the child.
    pub fn set_alignment(&mut self, alignment: Option<Alignment>) -> RenderUpdateImpact {
        if self.alignment == alignment {
            return RenderUpdateImpact::NONE;
        }
        self.alignment = alignment;
        RenderUpdateImpact::LAYOUT
    }

    /// Sets the inner padding, or clears it with `None`.
    ///
    /// `None` is not the same as `Some(EdgeInsets::ZERO)`: an explicit zero
    /// inset still gets its own (zero-inset) level in the stack this
    /// collapses and still gates a hit-test the way that level would; an
    /// absent padding gets no level at all, and — with every other option
    /// also absent — gates nothing, exactly like `Padding(margin) → child`
    /// with nothing in between.
    ///
    /// # Panics
    ///
    /// Debug builds panic on a negative inset, mirroring the Dart
    /// `assert(padding.isNonNegative)`: layout deflates the constraints by
    /// these insets and re-inflates the size by them, so a negative inset
    /// would report a size that does not contain the child.
    pub fn set_padding(&mut self, padding: Option<EdgeInsets>) -> RenderUpdateImpact {
        if let Some(padding) = padding {
            debug_assert!(
                padding.is_non_negative(),
                "RenderContainer padding must be non-negative, got {padding:?}"
            );
        }
        if self.padding == padding {
            return RenderUpdateImpact::NONE;
        }
        self.padding = padding;
        RenderUpdateImpact::LAYOUT
    }

    /// Sets the outer margin.
    ///
    /// # Panics
    ///
    /// Debug builds panic on a negative inset, for the reason given on
    /// [`set_padding`](Self::set_padding).
    pub fn set_margin(&mut self, margin: EdgeInsets) -> RenderUpdateImpact {
        debug_assert!(
            margin.is_non_negative(),
            "RenderContainer margin must be non-negative, got {margin:?}"
        );
        if self.margin == margin {
            return RenderUpdateImpact::NONE;
        }
        self.margin = margin;
        RenderUpdateImpact::LAYOUT
    }

    /// Sets the background color painted over the decoration.
    pub fn set_color(&mut self, color: Option<Color>) -> RenderUpdateImpact {
        if self.color == color {
            return RenderUpdateImpact::NONE;
        }
        self.color = color;
        RenderUpdateImpact::PAINT
    }

    /// States the whole motion of the background colour, drawn in place of [`color`](Self::color)
    /// until it settles, and only where that is set: the caller sets the colour the track rests at
    /// (ADR-0439 §2). The raster side then draws the motion with no frame from this tree and no
    /// paint of the container. The same track stated again after it settled is not drawn again.
    pub fn set_color_track(&mut self, track: Option<ColorTrack>) -> RenderUpdateImpact {
        if self.color_track.as_ref().map(|(track, _)| track) == track.as_ref() {
            return RenderUpdateImpact::NONE;
        }
        let drawn = self.drawn_color_track().is_some();
        self.color_track = track.map(|track| (track, false));
        if drawn || self.drawn_color_track().is_some() {
            RenderUpdateImpact::PAINT
        } else {
            RenderUpdateImpact::NONE
        }
    }

    /// The track the background is drawn by: `None` without one or without a colour, and once the
    /// raster side drew it settled.
    #[must_use]
    pub fn drawn_color_track(&self) -> Option<&ColorTrack> {
        match &self.color_track {
            Some((track, false)) if self.color.is_some() => Some(track),
            _ => None,
        }
    }

    /// Sets the decoration painted behind the child.
    pub fn set_decoration(&mut self, decoration: Option<BoxDecoration>) -> RenderUpdateImpact {
        if self.decoration.as_deref() == decoration.as_ref() {
            return RenderUpdateImpact::NONE;
        }
        self.set_shared_decoration(decoration.map(Arc::new))
    }

    /// Sets the decoration painted behind the child to one held elsewhere too, as a
    /// `flui_widgets::Container` view holds the one it sets: the container
    /// keeps `decoration` itself, even when it equals the one it has, so the two are held once.
    /// The impact is [`set_decoration`](Self::set_decoration)'s.
    pub fn set_shared_decoration(
        &mut self,
        decoration: Option<Arc<BoxDecoration>>,
    ) -> RenderUpdateImpact {
        let before = self.decoration.as_deref();
        let impact = if before == decoration.as_deref() {
            RenderUpdateImpact::NONE
        } else if before.and_then(|d| d.border) != decoration.as_deref().and_then(|d| d.border) {
            RenderUpdateImpact::LAYOUT
        } else {
            RenderUpdateImpact::PAINT
        };
        self.decoration = decoration;
        impact
    }

    /// Sets the constraints imposed on the child in addition to the incoming
    /// ones.
    ///
    /// Normalizes via [`BoxConstraints::normalize`] and rounds through
    /// [`BoxConstraints::round_for_cache`] the same way
    /// [`crate::RenderConstrainedBox`] does, so user-supplied `f64` width/
    /// height do not thrash the layout cache.
    pub fn set_additional_constraints(
        &mut self,
        constraints: Option<BoxConstraints>,
    ) -> RenderUpdateImpact {
        let constraints = constraints.map(|c| c.normalize().round_for_cache());
        if self.additional_constraints == constraints {
            return RenderUpdateImpact::NONE;
        }
        self.additional_constraints = constraints;
        RenderUpdateImpact::LAYOUT
    }

    /// Sets the paint transform.
    ///
    /// Impact matches [`crate::RenderTransform::set_transform`]: a matrix that
    /// stays inside the layered range (owns a `TransformLayer` both before and
    /// after) reports [`RenderUpdateImpact::COMPOSITED_LAYER_UPDATE`] so the
    /// frame can patch that layer; crossing into or out of the range (none ↔
    /// some, a translation at rest ↔ anything else, or singular ↔
    /// non-singular) is structural and reports [`RenderUpdateImpact::PAINT`].
    pub fn set_transform(&mut self, transform: Option<Matrix4>) -> RenderUpdateImpact {
        if self.transform.as_deref() == transform.as_ref() {
            return RenderUpdateImpact::NONE;
        }
        let owned_before = self.owns_effect_layer();
        match (&mut self.transform, transform) {
            (Some(held), Some(transform)) => **held = transform,
            (held, transform) => *held = transform.map(Box::new),
        }
        let owned_after = self.owns_effect_layer();
        let paint_or_layer = if owned_before && owned_after {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        } else {
            RenderUpdateImpact::PAINT
        };
        paint_or_layer | RenderUpdateImpact::SEMANTICS
    }

    /// States whether a run or a gesture is changing the container's transform; `AtRest` when
    /// never called (ADR-0425 §2).
    ///
    /// Impact matches [`crate::RenderTransform::set_motion`]: a statement that keeps a layer on
    /// both sides patches it, and one that crosses `transform_owns_layer` repaints.
    pub fn set_transform_motion(&mut self, motion: Motion) -> RenderUpdateImpact {
        if self.transform_motion == motion {
            return RenderUpdateImpact::NONE;
        }
        let owned_before = self.owns_effect_layer();
        self.transform_motion = motion;
        let owned_after = self.owns_effect_layer();
        match (owned_before, owned_after) {
            (true, true) => RenderUpdateImpact::COMPOSITED_LAYER_UPDATE,
            (false, false) => RenderUpdateImpact::NONE,
            _ => RenderUpdateImpact::PAINT,
        }
    }

    /// Whether [`paint_effects`](RenderBox::paint_effects) currently owns a
    /// `TransformLayer`.
    ///
    /// True only for a matrix [`transform_owns_layer`] carries as a layer with
    /// the stated motion. Unlike `RenderTransform`, a child is not required: a
    /// childless container still paints its chrome, so the layer wraps that
    /// fragment too.
    fn owns_effect_layer(&self) -> bool {
        self.transform()
            .is_some_and(|matrix| transform_owns_layer(&matrix, self.transform_motion))
    }

    /// Builder form of [`set_alignment`](Self::set_alignment).
    #[must_use]
    pub fn with_alignment(mut self, alignment: Alignment) -> Self {
        let _ = self.set_alignment(Some(alignment));
        self
    }

    /// Builder form of [`set_padding`](Self::set_padding), setting an
    /// explicit padding. There is no `without_padding`/`None` builder form:
    /// [`new`](Self::new)'s default already leaves padding unset.
    #[must_use]
    pub fn with_padding(mut self, padding: EdgeInsets) -> Self {
        let _ = self.set_padding(Some(padding));
        self
    }

    /// Builder form of [`set_margin`](Self::set_margin).
    #[must_use]
    pub fn with_margin(mut self, margin: EdgeInsets) -> Self {
        let _ = self.set_margin(margin);
        self
    }

    /// Builder form of [`set_color`](Self::set_color).
    #[must_use]
    pub fn with_color(mut self, color: Color) -> Self {
        let _ = self.set_color(Some(color));
        self
    }

    /// Builder form of [`set_decoration`](Self::set_decoration).
    #[must_use]
    pub fn with_decoration(mut self, decoration: BoxDecoration) -> Self {
        let _ = self.set_decoration(Some(decoration));
        self
    }

    /// Builder form of
    /// [`set_additional_constraints`](Self::set_additional_constraints).
    #[must_use]
    pub fn with_additional_constraints(mut self, constraints: BoxConstraints) -> Self {
        let _ = self.set_additional_constraints(Some(constraints));
        self
    }

    /// Builder form of [`set_transform`](Self::set_transform).
    #[must_use]
    pub fn with_transform(mut self, transform: Matrix4) -> Self {
        let _ = self.set_transform(Some(transform));
        self
    }

    /// The child's laid-out offset within this box, valid after layout.
    pub fn child_offset(&self) -> Offset {
        self.child_offset
    }

    /// The decorated area's extent — the box inside the margin — valid after
    /// layout.
    pub fn inner_size(&self) -> Size {
        self.inner_size
    }

    /// The content extent of a childless container: fill a bounded axis,
    /// collapse an unbounded one.
    ///
    /// The stack this collapses picks between three childless shapes — the
    /// placeholder `LimitedBox(0, 0, child: ConstrainedBox(expand))`, an empty
    /// `Align`, and nothing at all — on whether the additional constraints are
    /// tight and whether an alignment is set. **All three produce this same
    /// size**, so the branch survives in the widget layer only because that
    /// layer has to name *some* widget:
    ///
    /// * the placeholder gives `bounded ? max : min` directly;
    /// * an empty `Align` proposes `max.isInfinite ? 0 : infinity` and then
    ///   constrains it, which lands on the same two values;
    /// * the third shape is reachable only under tight additional
    ///   constraints, where `min == max` makes every candidate coincide.
    ///
    /// Collapsing the stack therefore collapses the branch too. The resulting
    /// size is pinned by
    /// `harness_container_childless_fills_bounded_and_collapses_unbounded`;
    /// no test diffs it against the three shapes themselves.
    fn childless_content_size(constraints: &BoxConstraints) -> Size {
        let width = if constraints.has_bounded_width() {
            constraints.max_width
        } else {
            constraints.min_width
        };
        let height = if constraints.has_bounded_height() {
            constraints.max_height
        } else {
            constraints.min_height
        };
        constraints.constrain(Size::new(width, height))
    }

    /// Constraints handed to the padding level: incoming, deflated by the
    /// margin, then narrowed by the additional constraints.
    fn inner_constraints(&self, constraints: &BoxConstraints) -> BoxConstraints {
        let after_margin = constraints.deflate(self.margin);
        match self.additional_constraints {
            Some(additional) => additional.enforce(&after_margin),
            None => after_margin,
        }
    }

    /// Grows the content extent back through the padding and margin, applying
    /// each level's own `constrain` exactly where the stack would.
    fn inflate(
        &self,
        constraints: &BoxConstraints,
        inner_constraints: &BoxConstraints,
        content_size: Size,
        padding: EdgeInsets,
    ) -> (Size, Size) {
        let inner_size = inner_constraints.constrain(Size::new(
            content_size.width + padding.horizontal_total(),
            content_size.height + padding.vertical_total(),
        ));
        let outer_size = constraints.constrain(Size::new(
            inner_size.width + self.margin.horizontal_total(),
            inner_size.height + self.margin.vertical_total(),
        ));
        (inner_size, outer_size)
    }

    /// The child's offset from this box's origin, given the alignment's
    /// contribution inside the content area.
    fn child_offset_for(&self, align_offset: Offset, padding: EdgeInsets) -> Offset {
        Offset::new(
            self.margin.left + padding.left + align_offset.dx,
            self.margin.top + padding.top + align_offset.dy,
        )
    }

    /// The translation the transform contributes directly in `paint`.
    ///
    /// A matrix [`transform_owns_layer`] does not carry as a layer (a
    /// translation at rest, or the identity while moving) is applied as a
    /// plain offset with no compositing layer: the same fork `RenderTransform`
    /// takes, and the reason `Container(transform: translate)` does not pay
    /// for a layer. Anything else goes through
    /// [`paint_effects`](RenderBox::paint_effects).
    fn paint_translation(&self) -> Offset {
        self.transform()
            .and_then(|matrix| offset_of_unlayered(&matrix, self.transform_motion))
            .unwrap_or(Offset::ZERO)
    }
}

impl flui_foundation::inspect::Inspect for RenderContainer {
    fn kind(&self) -> &'static str {
        "RenderContainer"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        if let Some(alignment) = &self.alignment {
            out.field("alignment", alignment)
                .unit(flui_foundation::inspect::Unit::Fraction);
        }
        // Reported as its effective (zero-defaulted) value unconditionally,
        // like `margin`: `padding` is an `Option` but nothing downstream
        // expects the field to disappear when unset. `has_padding` is not
        // exposed the way `hasConstraints`/`hasTransform` are; add it if a
        // consumer ever needs to tell "unset" from "explicitly zero".
        out.field("padding", &self.padding.unwrap_or_default());
        out.field("margin", &self.margin);
        out.field("color", &self.color);
        if let Some(decoration) = &self.decoration {
            #[expect(
                deprecated,
                reason = "BoxDecoration is a composite with no typed value"
            )]
            out.value(
                "decoration",
                flui_foundation::inspect::Value::Debug(flui_foundation::inspect::Untyped::new(
                    decoration,
                )),
            );
        }
        out.field("hasConstraints", &self.additional_constraints.is_some());
        out.field("hasTransform", &self.transform.is_some());
    }
}

impl RenderBox for RenderContainer {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        let inner_constraints = self.inner_constraints(&constraints);
        let padding = self.padding_at(|| ctx.device_pixel_ratio());
        let content_constraints = inner_constraints.deflate(padding);

        self.has_child = ctx.child_count() > 0;

        let content_size = if self.has_child {
            // With an alignment the child is laid out loose and placed inside
            // the resulting box (the `Align` level); without one it takes the
            // content constraints directly and the box is exactly its size.
            let (align_offset, content_size) = if let Some(alignment) = self.alignment {
                let child_size = ctx.layout_child(0, content_constraints.loosen())?;
                let content_size =
                    positioned_box_size(&content_constraints, child_size, None, None);
                (
                    alignment.along_size(content_size - child_size),
                    content_size,
                )
            } else {
                (Offset::ZERO, ctx.layout_child(0, content_constraints)?)
            };

            self.child_offset = self.child_offset_for(align_offset, padding);
            ctx.position_child(0, self.child_offset);
            self.child_baselines = [
                ctx.child_distance_to_actual_baseline(0, TextBaseline::Alphabetic)?,
                ctx.child_distance_to_actual_baseline(0, TextBaseline::Ideographic)?,
            ];
            content_size
        } else {
            self.child_offset = Offset::ZERO;
            self.child_baselines = [None; 2];
            Self::childless_content_size(&content_constraints)
        };

        self.content_size = content_size;
        let (inner_size, outer_size) =
            self.inflate(&constraints, &inner_constraints, content_size, padding);
        self.layout_padding = padding;
        self.inner_size = inner_size;
        Ok(outer_size)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let index = match baseline {
            TextBaseline::Alphabetic => 0,
            TextBaseline::Ideographic => 1,
        };
        Ok(self.child_baselines[index].map(|raw| raw + self.child_offset.dy))
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        // Tight additional width answers the query; asking the child would
        // hit LayoutBuilder's unsupported-intrinsics path even though the
        // result is discarded (same short-circuit as RenderConstrainedBox).
        if self.additional_width_is_tight() {
            return Ok(self.intrinsic_width(0.0, EdgeInsets::ZERO));
        }
        let padding = self.padding_at(|| ctx.device_pixel_ratio());
        let content_height =
            (height - self.margin.vertical_total() - padding.vertical_total()).max(0.0);
        let content = if ctx.child_count() == 0 {
            0.0
        } else {
            ctx.child_min_intrinsic_width(0, content_height)?
        };
        Ok(self.intrinsic_width(content, padding))
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if self.additional_width_is_tight() {
            return Ok(self.intrinsic_width(0.0, EdgeInsets::ZERO));
        }
        let padding = self.padding_at(|| ctx.device_pixel_ratio());
        let content_height =
            (height - self.margin.vertical_total() - padding.vertical_total()).max(0.0);
        let content = if ctx.child_count() == 0 {
            0.0
        } else {
            ctx.child_max_intrinsic_width(0, content_height)?
        };
        Ok(self.intrinsic_width(content, padding))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if self.additional_height_is_tight() {
            return Ok(self.intrinsic_height(0.0, EdgeInsets::ZERO));
        }
        let padding = self.padding_at(|| ctx.device_pixel_ratio());
        let content_width =
            (width - self.margin.horizontal_total() - padding.horizontal_total()).max(0.0);
        let content = if ctx.child_count() == 0 {
            0.0
        } else {
            ctx.child_min_intrinsic_height(0, content_width)?
        };
        Ok(self.intrinsic_height(content, padding))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        if self.additional_height_is_tight() {
            return Ok(self.intrinsic_height(0.0, EdgeInsets::ZERO));
        }
        let padding = self.padding_at(|| ctx.device_pixel_ratio());
        let content_width =
            (width - self.margin.horizontal_total() - padding.horizontal_total()).max(0.0);
        let content = if ctx.child_count() == 0 {
            0.0
        } else {
            ctx.child_max_intrinsic_height(0, content_width)?
        };
        Ok(self.intrinsic_height(content, padding))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        let inner_constraints = self.inner_constraints(&constraints);
        let padding = self.padding_at(|| ctx.device_pixel_ratio());
        let content_constraints = inner_constraints.deflate(padding);

        let content_size = if ctx.child_count() > 0 {
            match self.alignment {
                Some(_) => {
                    let child_size = ctx.child_dry_layout(0, content_constraints.loosen())?;
                    positioned_box_size(&content_constraints, child_size, None, None)
                }
                None => ctx.child_dry_layout(0, content_constraints)?,
            }
        } else {
            Self::childless_content_size(&content_constraints)
        };

        Ok(self
            .inflate(&constraints, &inner_constraints, content_size, padding)
            .1)
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        if ctx.child_count() == 0 {
            return Ok(None);
        }
        let inner_constraints = self.inner_constraints(&constraints);
        let padding = self.padding_at(|| ctx.device_pixel_ratio());
        let content_constraints = inner_constraints.deflate(padding);

        let (child_constraints, align_dy) = match self.alignment {
            Some(alignment) => {
                let loose = content_constraints.loosen();
                let child_size = ctx.child_dry_layout(0, loose)?;
                let content_size =
                    positioned_box_size(&content_constraints, child_size, None, None);
                let dy = alignment.along_size(content_size - child_size).dy;
                (loose, dy)
            }
            None => (content_constraints, 0.0),
        };
        Ok(ctx
            .child_dry_baseline(0, child_constraints, baseline)?
            .map(|child_baseline| {
                child_baseline
                    + self
                        .child_offset_for(Offset::new(0.0, align_dy), padding)
                        .dy
            }))
    }

    fn skip_paint(&self) -> bool {
        // A singular matrix compresses the subtree to a line or a point:
        // recording draw commands for it produces output that cannot occupy a
        // pixel.
        self.transform()
            .is_some_and(|matrix| matrix_collapses(&matrix))
    }

    /// Paints the decoration, then the color, then the child — the order of
    /// the stack this collapses, where `DecoratedBox` encloses `ColoredBox`,
    /// which encloses the content.
    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        let shift = self.paint_translation();
        let rect = Rect::from_origin_size(
            Point::new(self.margin.left + shift.dx, self.margin.top + shift.dy),
            self.inner_size,
        );

        if let Some(decoration) = &self.decoration {
            paint_decoration(ctx, decoration, rect, DecorationPaintOptions::default());
        }
        if let Some(color) = self.color {
            let fill = |ctx: &mut PaintContext<'_, Single>, color| {
                ctx.draw_within(rect, |canvas| canvas.draw_rect(rect, &Paint::fill(color)));
            };
            match self.drawn_color_track() {
                Some(track) => ctx.with_tint(track.clone(), |ctx| fill(ctx, Color::WHITE)),
                None => fill(ctx, color),
            }
        }
        if self.has_child {
            ctx.paint_child_at(self.child_offset + shift);
        }
    }

    /// The colour is drawn as set again.
    fn track_settled(&mut self, at: TrackTime) -> RenderUpdateImpact {
        match &mut self.color_track {
            Some((track, settled @ false)) if track.settles_at() <= at => {
                *settled = true;
                RenderUpdateImpact::PAINT
            }
            _ => RenderUpdateImpact::NONE,
        }
    }

    /// Reports the transform, with its stated motion, for the pipeline to wrap
    /// the whole recorded fragment, decoration included, in a `TransformLayer`.
    ///
    /// A matrix [`paint`](RenderBox::paint) applies as a plain offset
    /// (`paint_translation`) is excluded: reporting
    /// it here too would translate the content twice.
    fn paint_effects(&self, _size: Size) -> PaintEffects {
        match self.transform() {
            Some(matrix) if offset_of_unlayered(&matrix, self.transform_motion).is_none() => {
                PaintEffects::NONE.with_transform(paint_transform(matrix, self.transform_motion))
            }
            _ => PaintEffects::NONE,
        }
    }

    /// The whole transform, a translation at rest included: `paint` applies that
    /// one to the decoration and color as an offset rather than a layer.
    fn drawn_transform(&self, _size: Size) -> Option<Matrix4> {
        self.transform()
    }

    /// Folds the transform and the child's offset into a child-to-parent
    /// mapping.
    ///
    /// Unconditional in the transform, unlike `paint_effects` above: a pure
    /// translation still moves the child, and `local_to_global` and every
    /// hero flight built on it need that term in both branches.
    fn apply_paint_transform(
        &self,
        _child: usize,
        child_offset: Offset,
        _size: Size,
        transform: &mut Matrix4,
    ) {
        if let Some(matrix) = self.transform() {
            *transform *= matrix;
        }
        *transform *= Matrix4::translation(child_offset.dx, child_offset.dy, 0.0);
    }

    fn hit_test_transform(&self, _size: Size, _at: flui_layer::TrackTime) -> Option<Matrix4> {
        self.transform()
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        // The walk inverted `hit_test_transform` once and mapped the position
        // through it (refusing a degenerate matrix before this call), so the
        // margin gate and the child / decoration / color tests below all read
        // it in the untransformed box they live in.
        let position = *ctx.position();

        let size = ctx.own_size();
        let inside = position.dx >= 0.0
            && position.dx < size.width
            && position.dy >= 0.0
            && position.dy < size.height;
        if !inside {
            return false;
        }

        let rect = Rect::from_origin_size(
            Point::new(self.margin.left, self.margin.top),
            self.inner_size,
        );
        // Half-open on the inner box, matching `is_within_own_size` on the
        // stacked `DecoratedBox`. `Rect::contains` is inclusive on `max`,
        // and after collapse that max sits inside our outer (margin-included)
        // size, so an inclusive test would hit a pixel the stack misses.
        let inside_decoration = position.dx >= rect.min.x
            && position.dx < rect.max.x
            && position.dy >= rect.min.y
            && position.dy < rect.max.y;

        // Child before self: the decoration's shape excludes its rounded
        // corners, and a child hittable in a cut-out must still be reachable.
        //
        // But not before the boxes the stack itself gates the child behind
        // — and gates it behind only when a level actually exists there.
        // `Container.build` inserts `Padding`/`ColoredBox`/`DecoratedBox`/
        // `ConstrainedBox` between `Padding(margin)` and the child only when
        // `padding`, `color`, `decoration` or `additional_constraints`
        // (respectively) is set; with NONE of those AND no alignment, the
        // composed shape is `Padding(margin) → child`, with nothing
        // between — no level, no gate, same as `RenderContainer` must be
        // here. (`_paddingIncludingDecoration` is null, hence no `Padding`
        // level, precisely when `padding` is unset AND the decoration
        // contributes no padding of its own; a decoration with a border
        // does, and then `decoration` is set, which gates below.)
        // Every level that DOES exist reports the SAME margin-offset
        // `inner_size` box and rejects a position outside it before
        // descending (`is_within_own_size`), so once any of them exists, a
        // point in the margin band must never reach the child — even when
        // the child's own `hit_test` does not bound itself, which
        // `RenderTransform` deliberately does not (a scaled child visually
        // covering more than its own laid-out box must still be reachable
        // across that whole area, so only the child decides).
        //
        // When an alignment is set, the stack also inserts an `Align` level
        // whose own box is the CONTENT area — inside the margin AND the
        // padding, narrower still (`RenderPositionedBox`/
        // `AligningShiftedBox::hit_test` gate on their own box the same
        // way) — so that box gates too, on top of whatever the paragraph
        // above already established.
        if self.has_child {
            let has_gated_level = self.padding.is_some()
                || self.color.is_some()
                || self.decoration.is_some()
                || self.additional_constraints.is_some()
                || self.alignment.is_some();
            let inner_gate = !has_gated_level || inside_decoration;
            let content_gate = self.alignment.is_none() || {
                let padding = self.layout_padding;
                let content_rect = Rect::from_origin_size(
                    Point::new(
                        self.margin.left + padding.left,
                        self.margin.top + padding.top,
                    ),
                    self.content_size,
                );
                position.dx >= content_rect.min.x
                    && position.dx < content_rect.max.x
                    && position.dy >= content_rect.min.y
                    && position.dy < content_rect.max.y
            };
            // The point is in the container's own frame, mapped through its transform by the
            // walk, and the child is tested at the offset its layout committed.
            if inner_gate && content_gate && ctx.hit_test_child_at_layout_offset(0) {
                return true;
            }
        }

        if !inside_decoration {
            return false;
        }
        if let Some(decoration) = &self.decoration
            && decoration.hit_test(rect, position)
        {
            return true;
        }
        // A colored box is hit-opaque across its whole rect.
        self.color.is_some()
    }
}

impl RenderContainer {
    fn additional_width_is_tight(&self) -> bool {
        self.additional_constraints
            .is_some_and(|c| c.has_bounded_width() && c.has_tight_width())
    }

    fn additional_height_is_tight(&self) -> bool {
        self.additional_constraints
            .is_some_and(|c| c.has_bounded_height() && c.has_tight_height())
    }

    /// Applies the additional constraints and the margin to a content-level
    /// intrinsic width, mirroring `RenderConstrainedBox`'s own intrinsics.
    fn intrinsic_width(&self, content: f64, padding: EdgeInsets) -> f64 {
        let padded = content + padding.horizontal_total();
        let constrained = match self.additional_constraints {
            Some(additional) if additional.has_bounded_width() && additional.has_tight_width() => {
                additional.min_width
            }
            Some(additional) if !additional.has_infinite_width() => {
                additional.constrain_width(padded)
            }
            _ => padded,
        };
        constrained + self.margin.horizontal_total()
    }

    /// Height counterpart of [`intrinsic_width`](Self::intrinsic_width).
    fn intrinsic_height(&self, content: f64, padding: EdgeInsets) -> f64 {
        let padded = content + padding.vertical_total();
        let constrained = match self.additional_constraints {
            Some(additional)
                if additional.has_bounded_height() && additional.has_tight_height() =>
            {
                additional.min_height
            }
            Some(additional) if !additional.has_infinite_height() => {
                additional.constrain_height(padded)
            }
            _ => padded,
        };
        constrained + self.margin.vertical_total()
    }
}

#[cfg(test)]
mod border_and_constraints_tests {
    use super::*;
    use flui_painting::styling::{Border, BorderSide, BorderStyle};

    #[test]
    fn set_decoration_returns_layout_when_border_changes_and_paint_otherwise() {
        let mut container = RenderContainer::new();
        let bg_only = BoxDecoration::with_color(Color::RED);
        assert_eq!(
            container.set_decoration(Some(bg_only.clone())),
            RenderUpdateImpact::PAINT
        );

        let with_border = bg_only.clone().set_border(Some(Border::all(BorderSide::new(
            Color::BLACK,
            2.0,
            BorderStyle::Solid,
        ))));
        assert_eq!(
            container.set_decoration(Some(with_border.clone())),
            RenderUpdateImpact::LAYOUT
        );

        let color_change_only = with_border.set_color(Some(Color::BLUE));
        assert_eq!(
            container.set_decoration(Some(color_change_only)),
            RenderUpdateImpact::PAINT
        );

        assert_eq!(
            container.set_decoration(Some(bg_only)),
            RenderUpdateImpact::LAYOUT
        );
    }

    #[test]
    fn set_additional_constraints_normalizes_inverted_and_nan_bounds() {
        let mut container = RenderContainer::new();
        let _ = container.set_additional_constraints(Some(BoxConstraints::new(
            120.0,
            40.0,
            f64::NAN,
            -5.0,
        )));
        let stored = container.additional_constraints().expect("stored");
        assert!(stored.min_width <= stored.max_width);
        assert!(stored.min_height <= stored.max_height);
        assert_eq!(stored, BoxConstraints::new(120.0, 120.0, 0.0, 0.0));
    }

    /// A shared decoration is held, not copied: the container keeps the one it is given,
    /// and one equal to it but held elsewhere replaces it with no impact, so a view that
    /// shares its decoration and the container hold one between them.
    #[test]
    fn a_shared_decoration_is_held_and_an_equal_one_replaces_it() {
        let mut container = RenderContainer::new();
        let first = Arc::new(BoxDecoration::with_color(Color::RED));
        assert_eq!(
            container.set_shared_decoration(Some(Arc::clone(&first))),
            RenderUpdateImpact::PAINT
        );
        assert!(std::ptr::eq(
            container.decoration().unwrap(),
            Arc::as_ptr(&first)
        ));

        let equal = Arc::new(BoxDecoration::with_color(Color::RED));
        assert_eq!(
            container.set_shared_decoration(Some(Arc::clone(&equal))),
            RenderUpdateImpact::NONE
        );
        assert!(
            std::ptr::eq(container.decoration().unwrap(), Arc::as_ptr(&equal)),
            "the container holds the new view's decoration, not a second one"
        );
        assert_eq!(Arc::strong_count(&first), 1, "the replaced one is let go");

        let held = std::ptr::from_ref(container.decoration().unwrap());
        assert_eq!(
            container.set_decoration(Some(BoxDecoration::with_color(Color::RED))),
            RenderUpdateImpact::NONE
        );
        assert!(
            std::ptr::eq(container.decoration().unwrap(), held),
            "an equal decoration given by value leaves the held one in place"
        );

        assert_eq!(
            container.set_shared_decoration(None),
            RenderUpdateImpact::PAINT
        );
        assert!(container.decoration().is_none());
    }

    /// A transform changed from one value to another is written into the box the
    /// container holds, and every value reads back.
    #[test]
    fn a_transform_reads_back_through_each_change() {
        let mut container = RenderContainer::new();
        assert_eq!(container.transform(), None);
        let _ = container.set_transform(Some(Matrix4::translation(4.0, 0.0, 0.0)));
        let held = container.transform.as_deref().map(std::ptr::from_ref);
        let _ = container.set_transform(Some(Matrix4::scaling(2.0, 2.0, 1.0)));
        assert_eq!(container.transform(), Some(Matrix4::scaling(2.0, 2.0, 1.0)));
        assert_eq!(
            container.transform.as_deref().map(std::ptr::from_ref),
            held,
            "a new value goes into the box the container has"
        );
        assert_eq!(
            container.set_transform(Some(Matrix4::scaling(2.0, 2.0, 1.0))),
            RenderUpdateImpact::NONE
        );
        let _ = container.set_transform(None);
        assert_eq!(container.transform(), None);
    }

    /// The transform a container's drawing is placed under is the whole one, a
    /// translation at rest included, which paint applies as an offset and not a layer.
    #[test]
    fn a_translation_at_rest_is_the_drawn_transform() {
        let translation = Matrix4::translation(6.0, 3.0, 0.0);
        let container = RenderContainer::new().with_transform(translation);
        let size = Size::new(10.0, 10.0);
        assert!(
            RenderBox::paint_effects(&container, size)
                .transform
                .is_none()
        );
        assert_eq!(
            RenderBox::drawn_transform(&container, size),
            Some(translation)
        );
    }

    /// Every container keeps the size of its layout state and the pointers to what most
    /// containers do without: a decoration is shared with the view that set it, and a
    /// transform is boxed. It was 944 bytes with both inline.
    #[test]
    fn a_container_without_a_transform_carries_no_matrix() {
        let size = std::mem::size_of::<RenderContainer>();
        assert!(size <= 320, "a RenderContainer takes {size} bytes");
    }
}
