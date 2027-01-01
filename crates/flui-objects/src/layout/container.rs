//! `RenderContainer`: margin, limits, decoration, padding, alignment and a transform in one render
//! object.
//!
//! The alternative is a conditional widget stack: from the child outward,
//! `Align` → `Padding` → `ColoredBox` → `DecoratedBox` → `ConstrainedBox` →
//! `Padding` (margin) → `Transform`, each layer present only while its
//! property is set. This object
//! reproduces that stack's observable geometry (layout, paint order, hit
//! testing, intrinsics and baselines) in a single node.
//!
//! Two things follow from collapsing the stack, and both are the point of it:
//!
//! * **The child's slot is structurally stable.** In the conditional stack an
//!   option that turns on or off inserts or removes a level between the parent
//!   and the child, so reconciliation diverges at that level and every element
//!   below it, an unkeyed stateful child included, is rebuilt from scratch.
//!   Here the options are *fields*, so no element moves and no state is lost.
//! * **Node count depends on whether there is a child.** With a child,
//!   the stack costs zero extra nodes at identity (no options set: the widget
//!   passes the child straight through) and exactly one extra node per option
//!   set below that, so folding into `RenderContainer` is a wash on count at
//!   one option and only wins from two up. **Childless, the stack is never
//!   free**: it reaches for a two-node placeholder (`LimitedBox` +
//!   `ConstrainedBox`) even with no option set at all, so the collapse already
//!   wins there; the only childless tie is a *tight* effective constraint,
//!   which suppresses the placeholder and leaves a single `ConstrainedBox`
//!   against this one node. A lone `width` does not qualify:
//!   `BoxConstraints::is_tight` requires both axes.
//!
//! The collapsed node is heavier than whichever single-purpose object the stack
//! would have used: it carries every field whether or not that option is set.
//! The reason for the collapse is the stable child slot, not a lighter tree.
//!
//! See `crates/flui-widgets/ARCHITECTURE.md`, "`Container` is one render object, not a
//! conditional widget stack".

use std::sync::Arc;

use flui_foundation::geometry::{Axis, DevicePixelRatio, EdgeInsets, Matrix4, Offset, Rect, Size};
use flui_foundation::inspect::{DebugField, Fields, Inspect, Unit, Value};
use flui_interaction::pointer::HitTestBehavior;
use flui_layer::{ColorTrack, DecorationTrack};
use flui_painting::Alignment;
use flui_painting::paint::Paint;
use flui_painting::styling::{BoxDecoration, Color, DecorationPaintOptions};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::{
    BoxLayout, Hit, Hooks, KidsOf, LayoutContext, One, Pose, Reading, Render, RenderConfig, Room,
    Stated,
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::PaintTransform;
use flui_rendering::{RenderResult, RenderUpdateImpact};

use crate::decoration_paint::paint_decoration;
use crate::layout::transform_change;

/// A render object that composes `Container`'s optional layers in one node.
///
/// Every option defaults to "absent", which reproduces the stack that omits
/// the corresponding layer: no padding inset, no additional constraints, no
/// alignment, no background, and no transform. `margin` alone stays a plain
/// `EdgeInsets` rather than `Option<EdgeInsets>`: unlike `padding`, whether
/// its own `Padding(margin)` level exists in the stack never changes what a
/// hit test gates on (that level's box always coincides with this node's own),
/// so there is nothing an `Option` would let a caller distinguish.
///
/// # Example
///
/// ```
/// use flui_foundation::geometry::{EdgeInsets, Size};
/// use flui_objects::{RenderColoredBox, RenderContainer};
/// use flui_painting::styling::Color;
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::testing::{Probe, RenderTester, box_node};
///
/// let framed = RenderContainer::new()
///     .with_margin(EdgeInsets::all(4.0))
///     .with_padding(EdgeInsets::all(8.0))
///     .with_color(Color::WHITE);
/// let run = RenderTester::mount(
///     box_node(Mounted::new(framed)).child(box_node(RenderColoredBox::red(40.0, 30.0))),
/// )
/// .run_layout();
/// assert_eq!(run.box_geometry(run.root()), Size::new(64.0, 54.0));
/// ```
#[derive(Debug, Clone, Default, RenderConfig)]
#[keeps(DevicePixelRatio)]
pub struct RenderContainer {
    #[affects(layout)]
    alignment: Option<Alignment>,
    /// The child's inset from the decorated area, or `None` if never set.
    ///
    /// This is `Option`, not a plain `EdgeInsets` defaulting to zero,
    /// because the stack this collapses inserts a `Padding` level only
    /// when `padding` or a decoration's own padding (its border's resolved
    /// widths, folded in by layout) is set; an explicit
    /// zero inset still gets a (zero-inset) level, but an absent `padding`
    /// gets none at all.
    /// That absence is observable in hit testing: a level, even a zero-inset
    /// one, is hit in its own box alone; no level bounds nothing. See
    /// [`Self::reaches_child`].
    #[affects(layout)]
    padding: Option<EdgeInsets>,
    #[affects(layout)]
    margin: EdgeInsets,
    #[affects(by = ground_change)]
    color: Stated<Option<Color>, ColorTrack>,
    /// Shared with the `flui_widgets::Container` view that states it: the element keeps that view,
    /// so the decoration is held once, not once in the view and again here.
    #[affects(by = decoration_change)]
    decoration: Stated<Option<Arc<BoxDecoration>>, DecorationTrack>,
    /// Ordered, 0 or more and rounded.
    #[affects(layout)]
    additional_constraints: Option<BoxConstraints>,
    /// Shared with the view that states it: a [`PaintTransform`] inline would add 136 bytes to every
    /// container, and most have none.
    #[affects(by = view_change)]
    transform: Option<Arc<PaintTransform>>,
}

#[expect(clippy::ref_option, reason = "the derive lends the field as it is")]
fn view_change(
    shown: &Option<Arc<PaintTransform>>,
    next: &Option<Arc<PaintTransform>>,
) -> RenderUpdateImpact {
    let [shown, next] = [shown, next].map(Option::as_deref);
    let is_moved = shown.map(PaintTransform::matrix) != next.map(PaintTransform::matrix);
    let pose = |transform: Option<&PaintTransform>| transform.copied().map(Pose::from);
    transform_change(pose(shown).as_ref(), pose(next).as_ref(), is_moved)
}

/// A track without a colour draws nothing.
fn ground_change(
    shown: Reading<'_, Option<Color>, ColorTrack>,
    next: Reading<'_, Option<Color>, ColorTrack>,
) -> RenderUpdateImpact {
    if shown.value.is_none() && next.value.is_none() {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::PAINT
    }
}

/// The widths of a border are a part of the inset of the child. A track without a decoration draws
/// nothing.
fn decoration_change(
    shown: Reading<'_, Option<Arc<BoxDecoration>>, DecorationTrack>,
    next: Reading<'_, Option<Arc<BoxDecoration>>, DecorationTrack>,
) -> RenderUpdateImpact {
    let border = |decoration: &Option<Arc<BoxDecoration>>| decoration.as_deref()?.border;
    if shown.value.is_none() && next.value.is_none() {
        RenderUpdateImpact::NONE
    } else if border(shown.value) != border(next.value) {
        RenderUpdateImpact::LAYOUT
    } else {
        RenderUpdateImpact::PAINT
    }
}

impl RenderContainer {
    /// An unconfigured container: no insets, limits, chrome or transform.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The same with its child at `alignment` in the content area, which then takes all the room
    /// there is.
    #[must_use]
    pub fn with_alignment(mut self, alignment: impl Into<Option<Alignment>>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// The same with `padding` between the decorated area and the child.
    ///
    /// `None` is not the same as a zero inset, which still gets its own level in the stack this
    /// collapses and gates a hit test the way that level would. An absent padding gets no level
    /// at all and, with every other option also absent, gates nothing.
    ///
    /// # Panics
    ///
    /// Debug builds panic if an inset is negative: the box would report a size that does not hold
    /// its child. A release build applies it as given.
    #[must_use]
    pub fn with_padding(mut self, padding: impl Into<Option<EdgeInsets>>) -> Self {
        let padding = padding.into();
        debug_assert!(
            padding.is_none_or(|padding| padding.is_non_negative()),
            "RenderContainer padding must be non-negative, got {padding:?}"
        );
        self.padding = padding;
        self
    }

    /// The same with `margin` around the decorated area.
    ///
    /// # Panics
    ///
    /// Debug builds panic if an inset is negative, as [`with_padding`](Self::with_padding) does.
    #[must_use]
    pub fn with_margin(mut self, margin: EdgeInsets) -> Self {
        debug_assert!(
            margin.is_non_negative(),
            "RenderContainer margin must be non-negative, got {margin:?}"
        );
        self.margin = margin;
        self
    }

    /// The same filled with `color`, over the decoration.
    #[must_use]
    pub fn with_color(mut self, color: impl Into<Option<Color>>) -> Self {
        self.color = Stated::new(color.into()).with_track(self.color.track().cloned());
        self
    }

    /// The same with the whole motion of the background, drawn in place of the
    /// [colour](Self::with_color) until it settles, and only where that is set: the colour is the
    /// one the track rests at (ADR-0439 §2). The raster side then draws the motion with no frame
    /// from this tree and no paint of the container. The same track stated again after it settled
    /// is not drawn again.
    #[must_use]
    pub fn with_color_track(mut self, track: impl Into<Option<ColorTrack>>) -> Self {
        self.color = self.color.with_track(track.into());
        self
    }

    /// The same with `decoration` behind the child, given as it is or in an [`Arc`] held elsewhere
    /// too.
    #[must_use]
    pub fn with_decoration(mut self, decoration: impl Into<Arc<BoxDecoration>>) -> Self {
        let track = self.decoration.track().cloned();
        self.decoration = Stated::new(Some(decoration.into())).with_track(track);
        self
    }

    /// The same with the whole motion of the decoration, drawn in place of the
    /// [one held](Self::with_decoration) until it settles, and only where one is: that is the one the
    /// track rests at, and the container is laid out and hit by it, so a border that changes its
    /// widths is no motion for a track. Otherwise as [`with_color_track`](Self::with_color_track).
    #[must_use]
    pub fn with_decoration_track(mut self, track: impl Into<Option<DecorationTrack>>) -> Self {
        self.decoration = self.decoration.with_track(track.into());
        self
    }

    /// The same with the limits `constraints` for the decorated area, normalized: a bound that is
    /// negative or not a number becomes 0, and an upper bound below its lower one becomes that
    /// one.
    #[must_use]
    pub fn with_additional_constraints(
        mut self,
        constraints: impl Into<Option<BoxConstraints>>,
    ) -> Self {
        self.additional_constraints =
            (constraints.into()).map(|limits| limits.normalize().round_for_cache());
        self
    }

    /// The same shown through `transform`, its margin included. Whether a run or a gesture is
    /// changing it is a part of the value (ADR-0425 §2).
    #[must_use]
    pub fn with_transform(mut self, transform: impl Into<Arc<PaintTransform>>) -> Self {
        self.transform = Some(transform.into());
        self
    }

    /// The alignment applied to the child, if any.
    #[must_use]
    pub const fn alignment(&self) -> Option<Alignment> {
        self.alignment
    }

    /// The inner padding, if set.
    #[must_use]
    pub const fn padding(&self) -> Option<EdgeInsets> {
        self.padding
    }

    /// The outer margin.
    #[must_use]
    pub const fn margin(&self) -> EdgeInsets {
        self.margin
    }

    /// The background colour, if any.
    #[must_use]
    pub const fn color(&self) -> Option<Color> {
        *self.color.value()
    }

    /// The track the background is drawn by: `None` without one or without a colour, and once the
    /// raster side drew it settled.
    #[must_use]
    pub fn drawn_color_track(&self) -> Option<&ColorTrack> {
        self.color().and(self.color.track())
    }

    /// The decoration, if any.
    #[must_use]
    pub fn decoration(&self) -> Option<&BoxDecoration> {
        self.decoration.value().as_deref()
    }

    /// The track the decoration is drawn by: `None` without one or without a decoration, and once
    /// the raster side drew it settled.
    #[must_use]
    pub fn drawn_decoration_track(&self) -> Option<&DecorationTrack> {
        self.decoration().and(self.decoration.track())
    }

    /// The additional constraints, normalized, if any.
    #[must_use]
    pub const fn additional_constraints(&self) -> Option<BoxConstraints> {
        self.additional_constraints
    }

    /// The matrix the container is shown through, if any.
    #[must_use]
    pub fn transform(&self) -> Option<Matrix4> {
        self.transform.as_deref().map(|shown| *shown.matrix())
    }

    /// The area inside the margin of a container of `size`: the box of the `DecoratedBox` and the
    /// `ColoredBox` of the stack.
    fn decorated(&self, size: Size) -> Rect {
        Rect::from_ltwh(
            self.margin.left,
            self.margin.top,
            (size.width - self.margin.horizontal_total()).max(0.0),
            (size.height - self.margin.vertical_total()).max(0.0),
        )
    }

    /// Whether the stack would ask the child at `at`, in the coordinates of the container.
    ///
    /// Each of the levels it has between the margin and the child is hit in its own box alone, and
    /// each but `Align` has the decorated area for its box. So a point in the margin reaches the
    /// child only with none of them, even though the child may be hit outside its own size, as a
    /// scaled one is. `Align`, there with an alignment, has the content area for its box.
    ///
    /// `ratio` is the one the border was laid out at.
    fn reaches_child(&self, size: Size, ratio: Option<DevicePixelRatio>, at: Offset) -> bool {
        let has_level = self.padding.is_some()
            || self.color().is_some()
            || self.decoration().is_some()
            || self.additional_constraints.is_some()
            || self.alignment.is_some();
        let decorated = self.decorated(size);
        (!has_level || is_inside(decorated, at))
            && (self.alignment.is_none() || {
                let by = self.content_insets(|| ratio.unwrap_or_default());
                is_inside(by.deflate_rect(decorated), at)
            })
    }

    /// What lies between the decorated area and the content. What of a border lies inside the box
    /// insets the child too, at the widths it is painted in (ADR-0425 §5). Without a border no ratio
    /// is read.
    fn content_insets(&self, ratio: impl FnOnce() -> DevicePixelRatio) -> EdgeInsets {
        let padding = self.padding.unwrap_or_default();
        match self.decoration().and_then(|decoration| decoration.border) {
            Some(border) => padding + border.resolve(ratio()).insets(),
            None => padding,
        }
    }
}

/// Whether `at` is in `area` without its right and bottom edges, as a box is hit in its size:
/// [`Rect::contains`] includes them.
fn is_inside(area: Rect, at: Offset) -> bool {
    at.dx >= area.min.x && at.dx < area.max.x && at.dy >= area.min.y && at.dy < area.max.y
}

impl Inspect for RenderContainer {
    fn kind(&self) -> &'static str {
        "RenderContainer"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        if let Some(alignment) = &self.alignment {
            out.field("alignment", alignment).unit(Unit::Fraction);
        }
        // Its effective value, like `margin`: "unset" is told from "explicitly zero" by a hit test
        // alone.
        out.field("padding", &self.padding.unwrap_or_default());
        out.field("margin", &self.margin);
        out.field("color", &self.color());
        if let Some(decoration) = self.decoration.value() {
            #[expect(
                deprecated,
                reason = "BoxDecoration is a composite with no typed value"
            )]
            out.value("decoration", Value::Debug(DebugField::new(decoration)));
        }
        out.field("hasConstraints", &self.additional_constraints.is_some());
        if let Some(limits) = self.additional_constraints {
            let unit = Unit::LogicalPx;
            out.field("additional_min_width", &limits.min_width)
                .unit(unit);
            out.field("additional_min_height", &limits.min_height)
                .unit(unit);
            out.field("additional_max_width", &limits.max_width)
                .unit(unit);
            out.field("additional_max_height", &limits.max_height)
                .unit(unit);
        }
        out.field("hasTransform", &self.transform.is_some());
    }
}

impl Render for RenderContainer {
    type Children = One<BoxProtocol>;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .transform(|shown| shown.node.transform.as_deref().copied().map(Pose::from))
        // The order of the stack, where `DecoratedBox` encloses `ColoredBox`, which encloses the
        // content.
        .paint(|shown, ctx| {
            let node = shown.node;
            let area = node.decorated(shown.size);
            if let Some(track) = node.drawn_decoration_track() {
                ctx.draw_moving_decoration(track.clone(), area);
            } else if let Some(decoration) = node.decoration() {
                let options = DecorationPaintOptions::default();
                paint_decoration(ctx, decoration, None, area, options);
            }
            if let Some(color) = node.color() {
                let track = node.drawn_color_track();
                // A tint gives the coverage of what is drawn in it its colour.
                let ink = Paint::fill(track.map_or(color, |_| Color::WHITE));
                let fill = |ctx: &mut flui_rendering::context::PaintContext<'_, _>| {
                    ctx.draw_within(area, |canvas| canvas.draw_rect(area, &ink));
                };
                match track {
                    Some(track) => ctx.with_tint(track.clone(), fill),
                    None => fill(ctx),
                }
            }
            ctx.paint_child();
        })
        // The child first: a decoration has no hits in its cut corners, and a child there is still
        // hit.
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .hit_child(|shown, at| (shown.node).reaches_child(shown.size, shown.kept().copied(), at))
        // The colour is hit in its whole rectangle.
        .hit_self(|shown, at| {
            let node = shown.node;
            let area = node.decorated(shown.size);
            is_inside(area, at)
                && (node.color().is_some()
                    || (node.decoration()).is_some_and(|decoration| decoration.hit_test(area, at)))
        });
}

impl BoxLayout for RenderContainer {
    /// Along an axis the additional constraints leave one extent, a question about the content is
    /// answered by that extent: the room then holds a number there, and the child, asked in it for
    /// the other axis, is never asked about its content along this one. One that has no answer
    /// about its content, as a `LayoutBuilder`, stands there for an empty one.
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let decorated = room.deflate(self.margin);
        let decorated = match self.additional_constraints {
            Some(own) => decorated
                .within(Axis::Horizontal, own.min_width..=own.max_width)
                .within(Axis::Vertical, own.min_height..=own.max_height),
            None => decorated,
        };
        let padding = self.content_insets(|| {
            let ratio = cx.device_pixel_ratio();
            // For the hits of an aligned child, which are bounded by the content.
            cx.keep(ratio);
            ratio
        });
        let content = decorated.deflate(padding);
        let origin = Offset::new(
            self.margin.left + padding.left,
            self.margin.top + padding.top,
        );

        let inside = match (child, self.alignment) {
            (Some(child), Some(alignment)) => {
                let child = child.layout(content.loosen())?;
                let size = content.fill(child.size());
                let at = origin + alignment.along_size(size - child.size());
                child.place(at);
                size
            }
            (Some(child), None) => {
                let child = child.layout(content)?;
                let size = child.size();
                child.place(origin);
                size
            }
            // The three shapes the stack has without a child, a placeholder, an empty `Align` and
            // nothing at all, take this one size.
            (None, _) => content.fill(Size::ZERO),
        };
        let within = decorated.clamp(Size::new(
            inside.width + padding.horizontal_total(),
            inside.height + padding.vertical_total(),
        ));
        Ok(Size::new(
            within.width + self.margin.horizontal_total(),
            within.height + self.margin.vertical_total(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_painting::styling::{Border, BorderSide, BorderStyle};
    use flui_rendering::layout::Mounted;

    #[test]
    fn a_decoration_lays_out_where_its_border_changes_and_paints_otherwise() {
        let of =
            |decoration: &BoxDecoration| RenderContainer::new().with_decoration(decoration.clone());
        let mut node = Mounted::new(RenderContainer::new());
        let ground = BoxDecoration::with_color(Color::RED);
        assert_eq!(node.update(&mut of(&ground)), RenderUpdateImpact::PAINT);

        let side = BorderSide::new(Color::BLACK, 2.0, BorderStyle::Solid);
        let bordered = ground.clone().set_border(Some(Border::all(side)));
        assert_eq!(node.update(&mut of(&bordered)), RenderUpdateImpact::LAYOUT);

        let blue = bordered.set_color(Some(Color::BLUE));
        assert_eq!(node.update(&mut of(&blue)), RenderUpdateImpact::PAINT);
        assert_eq!(node.update(&mut of(&ground)), RenderUpdateImpact::LAYOUT);
        assert_eq!(
            node.update(&mut RenderContainer::new()),
            RenderUpdateImpact::PAINT
        );
    }

    #[test]
    fn additional_constraints_are_normalized() {
        let inverted = BoxConstraints::new(120.0, 40.0, f64::NAN, -5.0);
        let node = RenderContainer::new().with_additional_constraints(inverted);
        assert_eq!(
            node.additional_constraints(),
            Some(BoxConstraints::new(120.0, 120.0, 0.0, 0.0))
        );
    }

    /// A shared decoration is held, not copied, and one equal to it but held elsewhere replaces it
    /// with no impact, so a view that shares its decoration and the container hold one between
    /// them.
    #[test]
    fn a_shared_decoration_is_held_and_an_equal_one_replaces_it() {
        let [first, equal] = [(); 2].map(|()| Arc::new(BoxDecoration::with_color(Color::RED)));
        let of = |decoration: &Arc<BoxDecoration>| {
            RenderContainer::new().with_decoration(Arc::clone(decoration))
        };
        let held = |node: &Mounted<RenderContainer>| {
            std::ptr::from_ref(node.configuration().decoration().expect("a decoration"))
        };
        let mut node = Mounted::new(of(&first));
        assert_eq!(held(&node), Arc::as_ptr(&first));

        assert_eq!(node.update(&mut of(&equal)), RenderUpdateImpact::NONE);
        assert_eq!(held(&node), Arc::as_ptr(&equal));
        assert_eq!(Arc::strong_count(&first), 1, "the replaced one is let go");
    }

    /// Every container keeps pointers to what most containers do without: a decoration and a
    /// transform, each shared with the view that states it. It was 944 bytes with both
    /// inline.
    #[test]
    fn a_container_without_a_transform_carries_no_matrix() {
        let size = size_of::<RenderContainer>();
        assert!(size <= 200, "a RenderContainer takes {size} bytes");
    }
}
