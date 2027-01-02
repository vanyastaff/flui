//! The optional behaviour of a render object, as one constant table.

use std::fmt;

use flui_foundation::PopupId;
use flui_foundation::geometry::{Axis, Offset, Rect};
use flui_foundation::inspect::Fields;
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::CursorRequest;
use flui_semantics::{SemanticsConfiguration, SemanticsRegions};

use super::{
    Children, Hit, LaidOutNode, Leaves, Pose, Presented, Render, RenderConfig, Room, SubtreeAnchor,
    Targets,
};
use crate::constraints::{MovesAlong, SliverConstraints, SliverGeometry};
use crate::context::PaintContext;
use crate::input_regions::InputRegionSink;
use crate::traits::{PaintClip, PaintEffects, TextBaseline};

/// A node's part in how the paint of its subtree is kept and measured. The answer belongs to the
/// type: it is a constant of its hooks, not a function of the configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Boundary {
    /// The subtree is recorded apart, so that what is inside and what is outside repaint alone.
    Repaint,
    /// A repaint boundary that descendants also measure their paint position from
    /// ([`PaintContext::paint_anchor`](crate::context::PaintContext::paint_anchor)).
    PaintAnchor,
}

/// Where a box's line of text is, for a parent that aligns its children by their baselines.
/// Without a child a box has none, whatever its [`Hooks::line`] answers.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Line {
    /// Where the child's is; of several, that of the first in their order that the box shows and that
    /// has one.
    Child,
    /// Where that of the child in this slot is, whatever the others have. A box that does not show it has
    /// no line.
    Of(usize),
    /// Where the one nearest to the top of the box is, of the children the box shows.
    Highest,
    /// Nowhere: the box has no baseline, whatever its child has.
    None,
    /// This far below the top of the box, whatever its child has.
    At(f64),
}

/// How a box places its children in runs, for [`Hooks::in_runs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "two axes and the edge each begins at (ADR-0440)"
)]
pub struct Runs {
    /// The axis the children of a run lie one after another along. The runs lie so along the other.
    pub along: Axis,
    /// Whether the first child of a run is the one at its right or lower end.
    pub children_from_far: bool,
    /// Whether the first run is the one furthest to the right or down.
    pub runs_from_far: bool,
}

/// What a position outside a node's own size meets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outside {
    /// Nothing.
    Misses,
    /// The child, which may paint there.
    ChildAsked,
    /// The child, which the node shows elsewhere than it lies.
    ChildShownElsewhere,
}

/// The paint of a node, its child included, by [`Hooks::paint`].
type Paint<T> =
    fn(&LaidOutNode<'_, T>, &mut PaintContext<'_, <<T as Render>::Children as Children>::Arity>);

/// Where the line of a box is, by [`Hooks::line`].
type LineOf<T> = fn(&T, TextBaseline) -> Line;

/// How far a move of the content shows what a sliver does to its child of that geometry right.
type MovesAlongOf<T> = fn(&T, &SliverConstraints, &SliverGeometry) -> MovesAlong;

/// Where the line of a box is in what its layout left, by [`Hooks::kept_line`].
type KeptLine<T> = fn(&<<T as RenderConfig>::Left as Leaves>::Value, TextBaseline) -> Option<f64>;

/// What cuts a node with its child, by [`Hooks::clip`] or [`Hooks::clip_in_paint`], or the child
/// alone, by [`Hooks::clip_child`].
type ClipOf<T> = fn(&LaidOutNode<'_, T>) -> Option<PaintClip>;

/// How a node is cut. One value, so that the last of the three hooks is the one that holds.
pub(super) enum Cut<T: Render> {
    /// It is not.
    Nothing,
    /// By a layer of its own, by [`Hooks::clip`].
    Layer(ClipOf<T>),
    /// By a scope of its own picture, by [`Hooks::clip_in_paint`].
    InPaint(ClipOf<T>),
    /// Its child alone, in a scope its paint opens itself, by [`Hooks::clip_child`].
    Child(ClipOf<T>),
}

impl<T: Render> Cut<T> {
    /// The shape it is cut to now, whichever hook says so.
    pub(super) fn shape(&self, laid_out_node: &LaidOutNode<'_, T>) -> Option<PaintClip> {
        match self {
            Self::Nothing => None,
            Self::Layer(clip) | Self::InPaint(clip) | Self::Child(clip) => clip(laid_out_node),
        }
    }
}

/// How the child of a box is seen, by [`Hooks::present`].
type Present<T> = fn(&LaidOutNode<'_, T>) -> Option<Presented>;

/// What a box is shown through, by [`Hooks::transform`].
type TransformOf<T> = fn(&LaidOutNode<'_, T>) -> Option<Pose>;

/// What the last layout of a node left that its geometry does not say, by [`Hooks::inspect`].
type InspectOf<T> = fn(&LaidOutNode<'_, T>, &mut Fields<'_>);

/// Whether a part of the node is hit at a position, and the cursor over it, by
/// [`Hooks::hit_over_child`] and [`Hooks::hit_under_child`].
pub(super) type HitAt<T> = fn(&LaidOutNode<'_, T>, Offset) -> Option<CursorRequest>;

/// The accessible parts of what a node draws, by [`Hooks::semantics_regions`].
type RegionsOf<T> = fn(&LaidOutNode<'_, T>) -> SemanticsRegions;

/// How a box placed its children in runs, by [`Hooks::in_runs`].
type RunsOf<T> = fn(&LaidOutNode<'_, T>) -> Option<Runs>;

/// The area a pointer of a kind reaches a node from, by [`Hooks::hit_area`].
type HitArea<T> = fn(&LaidOutNode<'_, T>, PointerKind) -> Option<Rect>;

/// The optional behaviour of a [`Render`]: a constant built from
/// [`NONE`](Self::NONE), one method for each hook.
///
/// ```
/// # use flui_foundation::inspect::Inspect;
/// # use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
/// # use flui_rendering::traits::{PaintEffects, PaintOpacity};
/// # #[derive(RenderConfig, Inspect)]
/// # struct RenderGhost { #[affects(paint)] gone: bool }
/// impl Render for RenderGhost {
///     type Children = Through;
///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
///         .effects(|_| PaintEffects::NONE.with_opacity(PaintOpacity::new(0.5)))
///         .skip_paint(|ghost| ghost.gone);
/// }
/// ```
///
/// A hook is a function of its arguments alone: it is asked outside a paint too, and its answer
/// is kept until an update of the configuration marks what the hook feeds. The hooks of a hit
/// test ([`hit`](Self::hit), [`hit_shape`](Self::hit_shape), [`hit_self`](Self::hit_self),
/// [`hit_child`](Self::hit_child), [`hit_over_child`](Self::hit_over_child),
/// [`hit_under_child`](Self::hit_under_child), [`hit_area`](Self::hit_area),
/// [`targets`](Self::targets)) are
/// asked at every one instead, so a
/// field that feeds them alone marks nothing.
pub struct Hooks<T: Render> {
    pub(super) effects: Option<fn(&LaidOutNode<'_, T>) -> PaintEffects>,
    pub(super) cut: Cut<T>,
    pub(super) paint: Option<Paint<T>>,
    pub(super) skip_paint: Option<fn(&T) -> bool>,
    pub(super) offstage: Option<fn(&T) -> bool>,
    pub(super) boundary: Option<Boundary>,
    pub(super) popup: Option<fn(&T) -> PopupId>,
    pub(super) line: Option<LineOf<T>>,
    pub(super) kept_line: Option<KeptLine<T>>,
    pub(super) present: Option<Present<T>>,
    pub(super) transform: Option<TransformOf<T>>,
    pub(super) same_room: Option<fn(&T, Room, Room) -> bool>,
    pub(super) moves_along: Option<MovesAlongOf<T>>,
    pub(super) fills_without_child: bool,
    pub(super) hit: Option<fn(&T) -> Hit>,
    pub(super) hit_shape: Option<fn(&LaidOutNode<'_, T>, Offset) -> bool>,
    pub(super) hit_self: Option<fn(&LaidOutNode<'_, T>, Offset) -> bool>,
    pub(super) hit_child: Option<fn(&LaidOutNode<'_, T>, Offset) -> bool>,
    pub(super) hit_over_child: Option<HitAt<T>>,
    pub(super) hit_under_child: Option<HitAt<T>>,
    pub(super) outside: Outside,
    pub(super) in_sequence: Option<fn(&T) -> Option<Axis>>,
    pub(super) in_runs: Option<RunsOf<T>>,
    pub(super) holds_children: bool,
    pub(super) hit_area: Option<HitArea<T>>,
    pub(super) targets: Option<fn(&T) -> Targets>,
    pub(super) adds_regions: Option<fn(&LaidOutNode<'_, T>, &mut InputRegionSink)>,
    pub(super) claims_presses: Option<fn(&T) -> bool>,
    pub(super) passes_presses: Option<fn(&T) -> bool>,
    pub(super) visits: Option<fn(&LaidOutNode<'_, T>, usize) -> bool>,
    pub(super) only_drawn: Option<fn(&T, usize) -> bool>,
    pub(super) semantics: Option<fn(&T, &mut SemanticsConfiguration)>,
    pub(super) semantics_regions: Option<RegionsOf<T>>,
    pub(super) excludes_semantics: Option<fn(&T) -> bool>,
    pub(super) reading_rank: Option<fn(&T) -> i32>,
    pub(super) identity: Option<fn(&T) -> Option<&SubtreeAnchor>>,
    pub(super) inspect: Option<InspectOf<T>>,
}

impl<T: Render> Hooks<T> {
    /// No hook: a node that adds nothing to what its kind of children does.
    pub const NONE: Self = Self {
        effects: None,
        cut: Cut::Nothing,
        paint: None,
        skip_paint: None,
        offstage: None,
        boundary: None,
        popup: None,
        line: None,
        kept_line: None,
        present: None,
        transform: None,
        same_room: None,
        moves_along: None,
        fills_without_child: false,
        hit: None,
        hit_shape: None,
        hit_self: None,
        hit_child: None,
        hit_over_child: None,
        hit_under_child: None,
        outside: Outside::Misses,
        in_sequence: None,
        in_runs: None,
        holds_children: false,
        hit_area: None,
        targets: None,
        adds_regions: None,
        claims_presses: None,
        passes_presses: None,
        visits: None,
        only_drawn: None,
        semantics: None,
        semantics_regions: None,
        excludes_semantics: None,
        reading_rank: None,
        identity: None,
        inspect: None,
    };

    /// The opacity and the filter the node's picture is shown under, its own paint included.
    /// Without the hook, the node has none of its own. A clip belongs to [`clip`](Self::clip), which cuts
    /// the hits and the semantics too; a transform here would change the picture alone, since hits
    /// and semantics do not read this hook: [`transform`](Self::transform) and
    /// [`present`](Self::present) move all of them.
    ///
    /// A filter and some blend modes change pixels nothing is drawn on, up to the clip around the
    /// node, so the pipeline leaves both out while the node has no child and no
    /// [`paint`](Self::paint) hook.
    #[must_use]
    pub const fn effects(mut self, hook: fn(&LaidOutNode<'_, T>) -> PaintEffects) -> Self {
        self.effects = Some(hook);
        self
    }

    /// The shape the node's subtree is cut to, its own paint included, in the node's coordinates.
    /// The one answer cuts all three: the picture, by a layer of its own; the hits, since a
    /// position outside the shape meets neither the node nor its child; and what assistive
    /// technology is told is shown, by the shape's
    /// [`approximate_bounds`](PaintClip::approximate_bounds). Under
    /// [`Clip::None`](flui_painting::paint::Clip::None) it cuts none of them and stays a layer, so
    /// that a change of the behaviour paints nothing again. `None` is no clip and no layer: the
    /// answer of a box that cuts only while something leaves it. A field that
    /// changes the shape marks the layer and the semantics. A shape that
    /// [holds nothing](PaintClip::is_empty) is hit nowhere, its edges included. Without the hook,
    /// nothing is cut.
    ///
    /// ```
    /// # use flui_foundation::geometry::{Point, Rect};
    /// # use flui_foundation::inspect::Inspect;
    /// # use flui_painting::paint::Clip;
    /// # use flui_rendering::RenderUpdateImpact;
    /// # use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
    /// # use flui_rendering::traits::PaintClip;
    /// /// Shows the top of its child alone.
    /// # #[derive(RenderConfig, Inspect)]
    /// struct RenderPeek {
    ///     #[affects(by = shown_height)]
    ///     height: f64,
    /// }
    ///
    /// fn shown_height(shown: &f64, next: &f64) -> RenderUpdateImpact {
    ///     if shown == next {
    ///         return RenderUpdateImpact::NONE;
    ///     }
    ///     RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    /// }
    ///
    /// impl Render for RenderPeek {
    ///     type Children = Through;
    ///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.clip(|shown| Some(PaintClip::Rect {
    ///         rect: Rect::from_xywh(0.0, 0.0, shown.size.width, shown.node.height),
    ///         behavior: Clip::HardEdge,
    ///     }));
    /// }
    /// ```
    ///
    /// The type serves a box tree. In a sliver tree it does so with
    /// [`Through<Kept>`](super::Through) alone, and does not compile with any other kind of children: a
    /// sliver is cut to a shape that follows from what its layout was given and gave
    /// ([`LaidOutNode::laid`]), stated in the coordinates it paints in.
    #[must_use]
    pub const fn clip(mut self, hook: fn(&LaidOutNode<'_, T>) -> Option<PaintClip>) -> Self {
        self.cut = Cut::Layer(hook);
        self
    }

    /// As [`clip`](Self::clip), but the clip is a part of the node's own picture and not a layer. A
    /// change of it paints the node, and a node out of view is known to draw nothing past it, whatever
    /// its paint does inside: the clip of a box that always cuts to its size, or of a sliver whose
    /// shape moves as it scrolls. A sliver paints nothing under a shape that [holds nothing](PaintClip::is_empty); a box paints there, so
    /// that a leader in it still leads.
    /// Of the hooks that cut the last one holds.
    ///
    /// The clip is inside the node's [`effects`](Self::effects): a blur there spreads the cut picture
    /// past the edge. A type with a [`present`](Self::present) hook has none: the matrix would move the
    /// clip with the picture. Together the two do not compile.
    #[must_use]
    pub const fn clip_in_paint(
        mut self,
        hook: fn(&LaidOutNode<'_, T>) -> Option<PaintClip>,
    ) -> Self {
        self.cut = Cut::InPaint(hook);
        self
    }

    /// The shape the child of a box is cut to while the node's own paint reaches past it: a surface
    /// that casts a shadow around the outline it cuts its content by. The [`paint`](Self::paint)
    /// hook, without which the type does not compile, draws what lies outside and opens the clip
    /// itself, around the child ([`PaintContext::with_clip`]). This hook cuts the other two by the
    /// same shape: a position outside it does not reach the child, though it may reach the node, and
    /// assistive technology is told of the child what the shape's
    /// [`approximate_bounds`](PaintClip::approximate_bounds) hold. Under
    /// [`Clip::None`](flui_painting::paint::Clip::None) it cuts neither. A field that changes the
    /// shape marks a paint and the semantics. Of the hooks that cut the last one holds.
    ///
    /// ```
    /// # use flui_foundation::geometry::{Point, Rect, Size};
    /// # use flui_foundation::inspect::Inspect;
    /// # use flui_painting::paint::{Clip, Paint};
    /// # use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
    /// # use flui_rendering::traits::PaintClip;
    /// /// Shows the top of its child alone, over a plate of its whole size.
    /// # #[derive(RenderConfig, Inspect)]
    /// struct RenderDrawer {}
    ///
    /// fn opening(size: Size) -> PaintClip {
    ///     PaintClip::Rect {
    ///         rect: Rect::from_xywh(0.0, 0.0, size.width, size.height / 2.0),
    ///         behavior: Clip::HardEdge,
    ///     }
    /// }
    ///
    /// impl Render for RenderDrawer {
    ///     type Children = Through;
    ///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
    ///         .paint(|shown, ctx| {
    ///             let plate = Rect::from_origin_size(Point::ZERO, shown.size);
    ///             ctx.canvas().draw_rect(plate, &Paint::default());
    ///             ctx.with_clip(opening(shown.size), |ctx| ctx.paint_child());
    ///         })
    ///         .clip_child(|shown| Some(opening(shown.size)));
    /// }
    /// ```
    ///
    /// A sliver has no such clip, so a type with the hook does not compile in a sliver tree.
    #[must_use]
    pub const fn clip_child(mut self, hook: fn(&LaidOutNode<'_, T>) -> Option<PaintClip>) -> Self {
        self.cut = Cut::Child(hook);
        self
    }

    /// The paint of the node, in its own coordinates, in place of the paint of its child alone:
    /// the hook paints the child itself, by [`PaintContext::paint_child`], which does nothing
    /// where there is none. A field that changes the picture marks a paint. Without the hook, the
    /// child is painted and nothing else.
    ///
    /// ```
    /// # use flui_foundation::geometry::{Point, Rect};
    /// # use flui_foundation::inspect::Inspect;
    /// # use flui_painting::paint::Paint;
    /// # use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
    /// /// Draws a plate behind its child.
    /// # #[derive(RenderConfig, Inspect)]
    /// struct RenderPlate {}
    ///
    /// impl Render for RenderPlate {
    ///     type Children = Through;
    ///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
    ///         let plate = Rect::from_origin_size(Point::ZERO, shown.size);
    ///         ctx.canvas().draw_rect(plate, &Paint::default());
    ///         ctx.paint_child();
    ///     });
    /// }
    /// ```
    #[must_use]
    pub const fn paint(mut self, hook: Paint<T>) -> Self {
        self.paint = Some(hook);
        self
    }

    /// Whether the node paints nothing, its children included. A field that changes the answer
    /// marks a paint. Without the hook, it paints.
    #[must_use]
    pub const fn skip_paint(mut self, hook: fn(&T) -> bool) -> Self {
        self.skip_paint = Some(hook);
        self
    }

    /// Whether the node is out of the picture with its child: it is not painted, not hit, adds no
    /// input region and leaves its descendants out of the semantics. The child is still laid out
    /// as it would be shown, so it keeps its state and its geometry can be read, while the node
    /// takes the least room: the smallest size of a box, which has no line of text then, and no
    /// extent in a sliver, whatever scroll correction the child asked for. A field that changes
    /// the answer marks a layout and the semantics. Without the hook, the node is in the picture.
    #[must_use]
    pub const fn offstage(mut self, hook: fn(&T) -> bool) -> Self {
        self.offstage = Some(hook);
        self
    }

    /// The node's part in how the paint of its subtree is kept. Without it, none.
    #[must_use]
    pub const fn boundary(mut self, boundary: Boundary) -> Self {
        self.boundary = Some(boundary);
        self
    }

    /// The popup of the window on whose surface the subtree is shown
    /// ([`RenderObject::popup`](crate::traits::RenderObject::popup)). The node is a
    /// [`PaintAnchor`](Boundary::PaintAnchor) whatever its [`boundary`](Self::boundary), draws
    /// through [`PaintContext::with_popup`](crate::context::PaintContext::with_popup) and stands in
    /// a box tree alone. Without the hook, the subtree is shown where the node is.
    #[must_use]
    pub const fn popup(mut self, hook: fn(&T) -> PopupId) -> Self {
        self.popup = Some(hook);
        self
    }

    /// Where the line of text of each kind is in a box, for a question before a layout and one
    /// after it. A field that changes the answer marks a layout. Without the hook, [`Line::Child`], and
    /// [`Line::None`] for the kind [`Many`](super::Many), whose children may each have one. A box without
    /// children (`()`) has no line, and the hook does not compile there. A sliver has no
    /// line, so there it says nothing.
    #[must_use]
    pub const fn line(mut self, hook: fn(&T, TextBaseline) -> Line) -> Self {
        self.line = Some(hook);
        self
    }

    /// How far below the top of the box the line of text of a kind is, read from what the layout gave to
    /// [`LayoutContext::keep`](super::LayoutContext::keep), for a box that knows its line once it
    /// is laid out: the one that the cells of a table's first row share. A question about the line
    /// runs the body and reads what it leaves. In place of [`line`](Self::line): a type with both
    /// does not compile. Of a type without `#[keeps(..)]` the hook is never called, and the box has
    /// no line.
    ///
    /// A question places no child laid by [`Kid::overlay`](super::Kid::overlay), so the line does not follow
    /// from what the body learns there.
    #[must_use]
    pub const fn kept_line(mut self, hook: KeptLine<T>) -> Self {
        self.kept_line = Some(hook);
        self
    }

    /// The matrix a box shows its child through, or `None` where it shows nothing of it: such a
    /// child is neither painted, hit nor described, and so is one whose matrix leaves no area of it. One
    /// answer moves all four: the picture, by a layer of its own or, for a plain move, without
    /// one; the hits, unless [`Presented::hits_follow`] says otherwise; and the coordinates that
    /// semantics and [`PipelineOwner::transform_to`](crate::pipeline::PipelineOwner::transform_to)
    /// map through. A [`clip`](Self::clip) of the box is in its own coordinates, outside the
    /// matrix. A field that changes the matrix marks a paint and the semantics; one that leaves
    /// it something other than a plain move, before and after, marks the layer in place of the
    /// paint. Without the hook, the child is seen where the layout placed it.
    ///
    /// ```
    /// # use flui_foundation::geometry::Matrix4;
    /// # use flui_foundation::inspect::Inspect;
    /// # use flui_rendering::layout::{Hooks, Presented, Render, RenderConfig, Through};
    /// /// Shows its child upside down.
    /// # #[derive(RenderConfig, Inspect)]
    /// struct RenderPuddle {}
    ///
    /// impl Render for RenderPuddle {
    ///     type Children = Through;
    ///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.present(|shown| {
    ///         let mirrored = Matrix4::scaling(1.0, -1.0, 1.0);
    ///         let below = Matrix4::translation(0.0, shown.size.height, 0.0);
    ///         Some(Presented::through(below * mirrored))
    ///     });
    /// }
    /// ```
    ///
    /// The type has no [`paint`](Self::paint), which would paint the child itself, no
    /// [`only_drawn`](Self::only_drawn) and no [`clip_in_paint`](Self::clip_in_paint), and its kind of
    /// children says where the child lies: [`Through`](super::Through), or [`One`](super::One)
    /// with [`Kept`](super::Kept). It serves a box tree alone. Anything else does not compile.
    #[must_use]
    pub const fn present(mut self, hook: fn(&LaidOutNode<'_, T>) -> Option<Presented>) -> Self {
        self.present = Some(hook);
        self
    }

    /// How the whole box is shown, its own paint included, or `None` where it is shown as it lies.
    /// One answer moves the picture, the hits of the box and of its child, and the coordinates that
    /// semantics and
    /// [`PipelineOwner::transform_to`](crate::pipeline::PipelineOwner::transform_to) map through;
    /// the other hooks of the hit test are asked in the coordinates of the box, before the matrix.
    /// Of a [collapsed](crate::traits::PaintTransform::is_collapsed) matrix nothing is painted and
    /// nothing is hit. The box is hit where it lies in place of where it is seen with
    /// [`Pose::hits_follow`], and drawn on its way by a track with [`Pose::drawn_by`].
    /// [`present`](Self::present) moves the child alone.
    ///
    /// A plain move at rest is painted without a layer unless [`Pose::keeps_layer`] asks for one, and any
    /// other matrix by one, as a track is,
    /// inside those of [`effects`](Self::effects): the opacity and the filter are outside the
    /// matrix. While the node has no child and no [`paint`](Self::paint) hook the pipeline leaves
    /// that layer out too. A field that changes the matrix or its motion marks the layer where one is
    /// there before and after
    /// ([`Pose::needs_layer`]) and a paint
    /// otherwise, and one that changes the matrix marks the semantics too. A field knows no size: an
    /// update of a layer the node turns out not to have is served by a paint.
    ///
    /// ```
    /// # use flui_foundation::geometry::Matrix4;
    /// # use flui_foundation::inspect::Inspect;
    /// # use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
    /// # use flui_rendering::traits::PaintTransform;
    /// /// Shows its child in a mirror.
    /// # #[derive(RenderConfig, Inspect)]
    /// struct RenderMirror {}
    ///
    /// impl Render for RenderMirror {
    ///     type Children = Through;
    ///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.transform(|shown| {
    ///         let turned = Matrix4::scaling(-1.0, 1.0, 1.0);
    ///         let back = Matrix4::translation(shown.size.width, 0.0, 0.0);
    ///         Some(PaintTransform::at_rest(back * turned).into())
    ///     });
    /// }
    /// ```
    ///
    /// The type has none of the hooks whose answer is read where the box lies and not where it is
    /// shown: [`present`](Self::present), [`clip`](Self::clip),
    /// [`clip_in_paint`](Self::clip_in_paint), [`clip_child`](Self::clip_child),
    /// [`popup`](Self::popup), [`hit_area`](Self::hit_area),
    /// [`semantics`](Self::semantics), [`semantics_regions`](Self::semantics_regions),
    /// [`adds_regions`](Self::adds_regions),
    /// [`claims_presses`](Self::claims_presses) and [`passes_presses`](Self::passes_presses). It
    /// serves a box tree alone. Anything else does not compile.
    #[must_use]
    pub const fn transform(mut self, hook: fn(&LaidOutNode<'_, T>) -> Option<Pose>) -> Self {
        self.transform = Some(hook);
        self
    }

    /// Whether a layout in one room is the layout in another: the box that was laid out in the
    /// first and fits the second is then not laid out again. For a box that holds its child to
    /// limits of its own and so cannot tell a window resized around it. Without the hook, no two
    /// rooms are the same.
    #[must_use]
    pub const fn same_room(mut self, hook: fn(&T, Room, Room) -> bool) -> Self {
        self.same_room = Some(hook);
        self
    }

    /// How far a move of the content shows what the node itself does to its child right: a clip that
    /// stays at the edge of the viewport does not move along once it is there
    /// ([`SliverGeometry::moves_along`](crate::constraints::SliverGeometry::moves_along)). For a sliver; a
    /// box has no scroll offset and is not asked. The geometry is the one of the child. Without the hook it
    /// moves as its child does.
    #[must_use]
    pub const fn moves_along(mut self, hook: MovesAlongOf<T>) -> Self {
        self.moves_along = Some(hook);
        self
    }

    /// Takes all the room its constraints give while it has no child, in place of the least, for
    /// a node that is an area by itself: a surface for the pointer stays one before it has
    /// content. A sliver without a child has no extent either way.
    #[must_use]
    pub const fn fills_without_child(mut self) -> Self {
        self.fills_without_child = true;
        self
    }

    /// What a position in the node's area meets. Without the hook, [`Hit::CHILD`], and for a box with
    /// no children (`()`) the node itself. A type with [`hit_over_child`](Self::hit_over_child) or
    /// [`hit_under_child`](Self::hit_under_child) has no `hit`: beside them the child alone is asked.
    #[must_use]
    pub const fn hit(mut self, hook: fn(&T) -> Hit) -> Self {
        self.hit = Some(hook);
        self
    }

    /// Whether a position in the node's own coordinates is in its area, asked of positions
    /// inside its size. Outside the shape neither the node nor its child is hit. Without the
    /// hook, the whole box is the area.
    ///
    /// A sliver has no such shape, so a type with the hook serves a box tree alone. Mounted in a
    /// sliver tree it does not compile.
    #[must_use]
    pub const fn hit_shape(mut self, hook: fn(&LaidOutNode<'_, T>, Offset) -> bool) -> Self {
        self.hit_shape = Some(hook);
        self
    }

    /// Whether the node itself is hit at a position in its area where its child is not, in the
    /// node's own coordinates. It narrows what [`hit`](Self::hit) says of the node: where it
    /// answers `false` the node lets the position through. The child is asked whatever it
    /// answers, unlike with [`hit_shape`](Self::hit_shape). Without the hook, the node is hit in
    /// its whole area.
    ///
    /// A sliver has no such shape, so a type with the hook does not compile in a sliver tree.
    #[must_use]
    pub const fn hit_self(mut self, hook: fn(&LaidOutNode<'_, T>, Offset) -> bool) -> Self {
        self.hit_self = Some(hook);
        self
    }

    /// Whether the child is asked at a position in the node's own coordinates, for a box whose child
    /// is hit in a part of it: inside the frame it is drawn in, or inside the area it is aligned in,
    /// computed from its size or [kept](super::LayoutContext::keep) by the layout. It narrows what
    /// [`hit`](Self::hit) says of the child.
    /// Where it answers `false` the node itself may still be hit. Without the hook, the child is
    /// asked wherever the node is.
    ///
    /// A sliver has no such part, so a type with the hook does not compile in a sliver tree.
    #[must_use]
    pub const fn hit_child(mut self, hook: fn(&LaidOutNode<'_, T>, Offset) -> bool) -> Self {
        self.hit_child = Some(hook);
        self
    }

    /// Whether the node is hit at a position in its own coordinates before its child is asked, and the
    /// cursor over it there: what the node draws over its child and takes the pointer by. `None`
    /// goes on to the child. The answer is the node's entry alone, and what lies below is not
    /// asked.
    ///
    /// ```
    /// # use flui_foundation::inspect::Inspect;
    /// # use flui_interaction::events::CursorIcon;
    /// # use flui_interaction::pointer::CursorRequest;
    /// # use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
    /// /// Takes the pointer along its right edge, over the child.
    /// # #[derive(RenderConfig, Inspect)]
    /// struct RenderGrip {}
    ///
    /// impl Render for RenderGrip {
    ///     type Children = Through;
    ///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.hit_over_child(|shown, at| {
    ///         let cursor = CursorRequest::Show(CursorIcon::EwResize.into());
    ///         (at.dx > shown.size.width - 4.0).then_some(cursor)
    ///     });
    /// }
    /// ```
    ///
    /// With this hook or with [`hit_under_child`](Self::hit_under_child) the two say all of where the
    /// node itself is hit, so the type has neither [`hit`](Self::hit) nor
    /// [`hit_self`](Self::hit_self). A sliver is hit in its hit test extent, so it has neither of the
    /// two. Anything else does not compile.
    #[must_use]
    pub const fn hit_over_child(
        mut self,
        hook: fn(&LaidOutNode<'_, T>, Offset) -> Option<CursorRequest>,
    ) -> Self {
        self.hit_over_child = Some(hook);
        self
    }

    /// As [`hit_over_child`](Self::hit_over_child), but asked where the child is not hit: what the node
    /// draws under its child. `None` lets the position through.
    #[must_use]
    pub const fn hit_under_child(
        mut self,
        hook: fn(&LaidOutNode<'_, T>, Offset) -> Option<CursorRequest>,
    ) -> Self {
        self.hit_under_child = Some(hook);
        self
    }

    /// Asks the child at a position outside the node's own size too, for a node whose child is
    /// shown elsewhere than it was laid out. The node itself is hit inside its size alone, and
    /// [`hit_shape`](Self::hit_shape) cuts nothing outside it. A type with the flag is not held
    /// to its size when a hit test looks for the child under a position (ADR-0440).
    ///
    /// A sliver is entered at a position in its hit test extent alone, so a type with the flag
    /// does not compile in a sliver tree. A node that shows its child where it lies and only sets no
    /// bound has [`bounds_no_hits`](Self::bounds_no_hits).
    #[must_use]
    pub const fn asks_child_outside_size(mut self) -> Self {
        self.outside = Outside::ChildShownElsewhere;
        self
    }

    /// Sets no bound of its own on the hits of its child: a position outside the node's size
    /// reaches a child that paints there, as it would without the node. The node itself is hit
    /// inside its size alone. A type with the flag is not held to its size when a hit test looks
    /// for the child under a position (ADR-0440).
    ///
    /// It holds in a sliver tree as it is: the node has its child's hit test extent there.
    #[must_use]
    pub const fn bounds_no_hits(mut self) -> Self {
        self.outside = Outside::ChildAsked;
        self
    }

    /// The axis along which the layout places every child after the one before it or, for each, before
    /// it, none over another; `None` where they may lie over each other. A hit test then finds
    /// the child under a position by a search, in place of asking one after another (ADR-0440).
    ///
    /// The hook answers for the last layout, so a field that changes the answer marks one. Beside
    /// [`only_drawn`](Self::only_drawn) each child is asked in turn.
    #[must_use]
    pub const fn in_sequence(mut self, hook: fn(&T) -> Option<Axis>) -> Self {
        self.in_sequence = Some(hook);
        self
    }

    /// States that the layout places the children in runs that lie one after another, as [`Runs`] says
    /// and none over another. It may leave out children after some of them, and place the last child
    /// anywhere. A hit test then finds the child under a position by a search (ADR-0440). `None` says that
    /// the last layout did not: a box that learns it from its children keeps the answer
    /// ([`LayoutContext::keep`](super::LayoutContext::keep)).
    ///
    /// The hook answers for the last layout, as [`in_sequence`](Self::in_sequence) does. Beside
    /// [`only_drawn`](Self::only_drawn) each child is asked in turn.
    #[must_use]
    pub const fn in_runs(mut self, hook: fn(&LaidOutNode<'_, T>) -> Option<Runs>) -> Self {
        self.in_runs = Some(hook);
        self
    }

    /// States that the children are meant to stand inside the box, so that an audit of the screen
    /// reports one past its edge as content without room
    /// ([`ContentFit::HoldsChildren`](crate::traits::ContentFit::HoldsChildren)). Without the
    /// hook, a child may stand anywhere.
    #[must_use]
    pub const fn holds_children(mut self) -> Self {
        self.holds_children = true;
        self
    }

    /// The area a pointer of a kind reaches the child from beyond the node's size, in its own
    /// coordinates, or `None` for no area but the box. It contains the box, and never outranks
    /// what the position lands on
    /// ([`RenderObject::hit_slop_area`](crate::traits::RenderObject::hit_slop_area)). A type
    /// with the hook is not held to its size when a hit test looks for the child under a
    /// position (ADR-0440). In a sliver tree it does not compile, as with
    /// [`hit_shape`](Self::hit_shape).
    #[must_use]
    pub const fn hit_area(
        mut self,
        hook: fn(&LaidOutNode<'_, T>, PointerKind) -> Option<Rect>,
    ) -> Self {
        self.hit_area = Some(hook);
        self
    }

    /// What the node's entry of a hit path carries. Without the hook, nothing.
    #[must_use]
    pub const fn targets(mut self, hook: fn(&T) -> Targets) -> Self {
        self.targets = Some(hook);
        self
    }

    /// The input regions the node adds, in its own coordinates. A field that changes them marks
    /// a paint, whose frame collects them again.
    ///
    /// The hook makes the type a source of regions, which the collection walks to: a type
    /// without it cannot add one.
    #[must_use]
    pub const fn adds_regions(
        mut self,
        hook: fn(&LaidOutNode<'_, T>, &mut InputRegionSink),
    ) -> Self {
        self.adds_regions = Some(hook);
        self
    }

    /// Whether a press on the node is the application's inside an area that moves the window, as
    /// a button in a title bar is. A field that changes the answer marks a paint, whose frame
    /// collects the regions again.
    #[must_use]
    pub const fn claims_presses(mut self, hook: fn(&T) -> bool) -> Self {
        self.claims_presses = Some(hook);
        self
    }

    /// Whether presses in the subtree move the window as the move area around it does
    /// ([`InputRegionSink::pass_presses_through`]). A field that changes the answer marks a
    /// paint. The hook adds no region, so it does not make the type a source of them.
    #[must_use]
    pub const fn passes_presses(mut self, hook: fn(&T) -> bool) -> Self {
        self.passes_presses = Some(hook);
        self
    }

    /// Whether the child in a slot is presented: a child that is not reaches neither the
    /// semantics tree nor the collection of input regions. Without the hook, each is.
    /// [`excludes_semantics`](Self::excludes_semantics) leaves out the semantics alone.
    #[must_use]
    pub const fn visits(mut self, hook: fn(&LaidOutNode<'_, T>, usize) -> bool) -> Self {
        self.visits = Some(hook);
        self
    }

    /// Whether the child in a slot is a part of the picture alone, as a mask or a decoration is: it is
    /// painted, and neither hit nor [presented](Self::visits). Without the hook, no child is.
    /// A type with a [`present`](Self::present) hook has none, since that child is the one shown:
    /// together the two do not compile.
    #[must_use]
    pub const fn only_drawn(mut self, hook: fn(&T, usize) -> bool) -> Self {
        self.only_drawn = Some(hook);
        self
    }

    /// Describes the node to assistive technology. A field that changes the description marks
    /// the semantics. Without the hook, the node says nothing of itself.
    #[must_use]
    pub const fn semantics(mut self, hook: fn(&T, &mut SemanticsConfiguration)) -> Self {
        self.semantics = Some(hook);
        self
    }

    /// Describes the parts of what the node draws that assistive technology reaches one by one, in the
    /// node's own coordinates, and where they are read against its child
    /// ([`RenderObject::semantics_regions`](crate::traits::RenderObject::semantics_regions)).
    /// A field that changes them marks the semantics. Without the hook, there are none.
    #[must_use]
    pub const fn semantics_regions(
        mut self,
        hook: fn(&LaidOutNode<'_, T>) -> SemanticsRegions,
    ) -> Self {
        self.semantics_regions = Some(hook);
        self
    }

    /// Whether assistive technology loses the node's descendants, which stay presented
    /// otherwise. A field that changes the answer marks the semantics. Without the hook, it
    /// keeps them.
    #[must_use]
    pub const fn excludes_semantics(mut self, hook: fn(&T) -> bool) -> Self {
        self.excludes_semantics = Some(hook);
        self
    }

    /// Where the node is read among its siblings, a lower rank first
    /// ([`RenderObject::reading_rank`](crate::traits::RenderObject::reading_rank)). A field that
    /// changes the answer marks the semantics. Without the hook, `0`.
    #[must_use]
    pub const fn reading_rank(mut self, hook: fn(&T) -> i32) -> Self {
        self.reading_rank = Some(hook);
        self
    }

    /// Where the node names itself while it is mounted. An update that brings another anchor
    /// moves the name there, so a field that holds one marks nothing. Without the hook, or while
    /// it answers `None`, nobody outside the tree learns which node it is.
    ///
    /// ```
    /// # use flui_foundation::inspect::Inspect;
    /// # use flui_rendering::layout::{Hooks, Render, RenderConfig, SubtreeAnchor, Through};
    /// # #[derive(RenderConfig, Inspect)]
    /// struct RenderLandmark {
    ///     #[affects(none)]
    ///     #[inspect(skip)]
    ///     anchor: SubtreeAnchor,
    /// }
    ///
    /// impl Render for RenderLandmark {
    ///     type Children = Through;
    ///     const HOOKS: Hooks<Self> =
    ///         Hooks::<Self>::NONE.identity(|landmark| Some(&landmark.anchor));
    /// }
    /// ```
    #[must_use]
    pub const fn identity(mut self, hook: fn(&T) -> Option<&SubtreeAnchor>) -> Self {
        self.identity = Some(hook);
        self
    }

    /// Writes what the last layout of the node left that its size or geometry does not say, for a
    /// snapshot and a record of the frame
    /// ([`RenderObject::inspect_layout`](crate::traits::RenderObject::inspect_layout)). What the
    /// configuration holds is written by its [`Inspect`](flui_foundation::inspect::Inspect), and what
    /// it remembers by the [`Memory`](super::Memory). Without the hook, nothing.
    #[must_use]
    pub const fn inspect(mut self, hook: InspectOf<T>) -> Self {
        self.inspect = Some(hook);
        self
    }
}

impl<T: Render> fmt::Debug for Hooks<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hooks")
            .field("effects", &self.effects.is_some())
            .field("clip", &matches!(self.cut, Cut::Layer(_)))
            .field("clip_in_paint", &matches!(self.cut, Cut::InPaint(_)))
            .field("clip_child", &matches!(self.cut, Cut::Child(_)))
            .field("paint", &self.paint.is_some())
            .field("skip_paint", &self.skip_paint.is_some())
            .field("offstage", &self.offstage.is_some())
            .field("boundary", &self.boundary)
            .field("popup", &self.popup.is_some())
            .field("line", &self.line.is_some())
            .field("kept_line", &self.kept_line.is_some())
            .field("present", &self.present.is_some())
            .field("transform", &self.transform.is_some())
            .field("same_room", &self.same_room.is_some())
            .field("moves_along", &self.moves_along.is_some())
            .field("fills_without_child", &self.fills_without_child)
            .field("hit", &self.hit.is_some())
            .field("hit_shape", &self.hit_shape.is_some())
            .field("hit_self", &self.hit_self.is_some())
            .field("hit_child", &self.hit_child.is_some())
            .field("hit_over_child", &self.hit_over_child.is_some())
            .field("hit_under_child", &self.hit_under_child.is_some())
            .field("outside", &self.outside)
            .field("in_sequence", &self.in_sequence.is_some())
            .field("in_runs", &self.in_runs.is_some())
            .field("holds_children", &self.holds_children)
            .field("hit_area", &self.hit_area.is_some())
            .field("targets", &self.targets.is_some())
            .field("adds_regions", &self.adds_regions.is_some())
            .field("claims_presses", &self.claims_presses.is_some())
            .field("passes_presses", &self.passes_presses.is_some())
            .field("visits", &self.visits.is_some())
            .field("only_drawn", &self.only_drawn.is_some())
            .field("semantics", &self.semantics.is_some())
            .field("semantics_regions", &self.semantics_regions.is_some())
            .field("excludes_semantics", &self.excludes_semantics.is_some())
            .field("reading_rank", &self.reading_rank.is_some())
            .field("identity", &self.identity.is_some())
            .field("inspect", &self.inspect.is_some())
            .finish()
    }
}
