//! The steps between two spaces, as a footprint crosses them outward: a chain of them and the
//! map each one applies.

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_painting::paint::ImageFilter;
use smallvec::SmallVec;

use super::camera::{Camera, FLAT_GRID};
use super::followers::UnresolvedReason;
use super::reach::{Reach, mapped, translated};
use crate::damage::sweep::Sweep;
use crate::layer::{Layer, TransformLayer, TransformMotion};
use crate::scene::version::Address;
use crate::track::TrackTime;

/// One step from a space into the one it holds, as a footprint crosses it
/// outward.
///
/// A step names its map rather than holding one: a placement or a layer's
/// offset is a translation, a transform layer is borrowed by reference, and a
/// follower's resolved map is held once by its chain ([`Links`]), so a step
/// stays the size of a rect and a chain copies no matrices.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Link<'v> {
    /// The inner space is the outer one moved by this offset.
    Translate(Offset),
    /// The inner space's map into the outer one, a transform layer's own,
    /// with the motion its driver states: the engine carries a moving
    /// translation in whole device pixels, which can land what it holds up
    /// to half a pixel from its true place (ADR-0425 §3).
    Matrix(&'v crate::TransformLayer),
    /// The inner space's map into the outer one, a follower's or a tracked
    /// transform's: the resolved map at this index of its chain.
    Resolved(usize),
    /// [`Link::Resolved`] of a tracked transform that is a translation at the moment read,
    /// and so is carried in whole device pixels as a moving [`Link::Matrix`] is.
    Carried(usize),
    /// [`Link::Resolved`] of a tracked transform that is no translation at the moment read: a
    /// moving matrix, drawn as it is.
    Swung(usize),
    /// Nothing inside lands outside this rect of the inner space.
    Clip(Rect<f64>, ClipEdges),
    /// What is inside lands anywhere this motion of the outer space takes it: what a track
    /// does over its whole time to the place the steps inside give it (ADR-0530 §2).
    Swept(Sweep),
    /// What is inside spreads or moves as the filter sends it. The filter's
    /// entry in its version, `None` for one read from its layer alone.
    Filter(&'v ImageFilter, Option<Address>),
    /// The effect itself changes this rect of the inner space.
    Extent(Rect<f64>),
    /// The effect itself changes every pixel the clips outside it allow.
    Everywhere,
    /// The page of a popup, over this rect of the inner space: drawn on a surface of its own and
    /// nowhere on this one, yet it has a place here (ADR-0536 §5).
    Popup(Rect<f64>),
    /// Nothing inside is drawn: a follower that resolves to nothing.
    Hidden,
}

impl Link<'_> {
    /// The device pixels this step's map can land what it holds from its true
    /// place, rounded up: one for a moving translation, which the engine
    /// carries in whole device pixels (ADR-0425 §3), and none for any other
    /// step. A moving matrix that is not a translation is drawn at its true
    /// matrix and adds nothing.
    pub(super) fn carried(&self) -> f64 {
        match self {
            Self::Matrix(layer)
                if layer.motion() == TransformMotion::Moving
                    && layer.transform().flattened().as_translation().is_some() =>
            {
                1.0
            }
            Self::Carried(_) => 1.0,
            _ => 0.0,
        }
    }
}

/// A chain of steps, outermost first, and the maps its [`Link::Resolved`]
/// steps name.
#[derive(Debug, Clone, Default)]
pub(crate) struct Links<'v> {
    steps: SmallVec<[Link<'v>; 16]>,
    resolved: SmallVec<[Matrix4; 2]>,
    /// The box over the parts of each plane that is drawn in parts, in its space, and how many
    /// steps stand outside it. The parts cut nothing of what a plane may
    /// change, so they are no step (ADR-0591 §4).
    parts: Vec<(usize, Rect<f64>)>,
}

/// How the edges of a clip's box take to the device grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ClipEdges {
    /// They are fitted to it with the shape the box is of, a rectangle's, a rounded one's or a
    /// superellipse's (ADR-0425 §4).
    Fitted,
    /// They bound a shape that is drawn where it is, a path's.
    AsDrawn,
}

/// One step from the surface inward to a drawing, as what fits edges to device pixels takes it
/// (ADR-0425 §3).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum GridStep {
    /// The inner space is the outer one under this map, whose driver states this motion.
    Map(Matrix4, TransformMotion),
    /// A clip to this rect of the space reached.
    Clip(Rect<f64>, ClipEdges),
}

/// The map one step applies.
#[derive(Clone, Copy)]
pub(super) enum Map {
    Translate(Offset),
    Matrix(Matrix4),
}

impl<'v> Links<'v> {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Forgets every step, keeping the room they took.
    pub(crate) fn clear(&mut self) {
        self.steps.clear();
        self.resolved.clear();
        self.parts.clear();
    }

    /// The steps, outermost first.
    pub(super) fn steps(&self) -> &[Link<'v>] {
        &self.steps
    }

    /// The boxes over the parts of the planes that stand right inside the first `outside` steps.
    pub(super) fn parts_inside(&self, outside: usize) -> impl Iterator<Item = Rect<f64>> + '_ {
        (self.parts.iter())
            .filter(move |(at, _)| *at == outside)
            .map(|&(_, over)| over)
    }

    pub(crate) fn push(&mut self, link: Link<'v>) {
        self.steps.push(link);
    }

    /// Appends a map no layer holds.
    pub(super) fn push_resolved(&mut self, map: Matrix4) {
        self.steps.push(Link::Resolved(self.resolved.len()));
        self.resolved.push(map);
    }

    /// Whether a step of it has a perspective.
    pub(super) fn has_camera(&self) -> bool {
        self.steps.iter().any(|link| self.is_camera(link))
    }

    /// Whether `link`, a step of it, has a perspective.
    pub(super) fn is_camera(&self, link: &Link<'v>) -> bool {
        matches!(self.map(link), Some(Map::Matrix(layer)) if layer.has_perspective_row())
    }

    /// Takes `ctm`, the map from the space around `link`, a step of this chain, to the surface, and
    /// `carried`, the device pixels its moving translations carry, into the space inside it.
    ///
    /// A step with a perspective leaves the map as it is and answers its camera: what is inside is
    /// drawn flat in the pixels around it, on a grid of its own ([`FLAT_GRID`]).
    pub(super) fn enter(
        &self,
        link: &Link<'v>,
        ctm: &mut Matrix4,
        carried: &mut f64,
    ) -> Option<Camera> {
        match self.map(link)? {
            Map::Matrix(layer) if layer.has_perspective_row() => {
                let around = std::mem::replace(carried, FLAT_GRID);
                return Some(Camera::of(ctm, &layer, around));
            }
            map => map.after(ctm),
        }
        *carried += link.carried();
        None
    }

    /// The steps that put what is under them on the device grid, for a chain read at a moment
    /// ([`GridStep`]).
    pub(super) fn grid_steps(&self) -> impl Iterator<Item = GridStep> + '_ {
        self.steps.iter().filter_map(|link| {
            if let Link::Clip(rect, edges) = *link {
                return Some(GridStep::Clip(rect, edges));
            }
            let motion = match link {
                // One with a track is a matrix of its own while the track moves it, and here once
                // that has settled.
                Link::Matrix(layer) => TransformMotion::when(
                    layer.track().is_none() && layer.motion() == TransformMotion::Moving,
                ),
                Link::Carried(_) | Link::Swung(_) => TransformMotion::Moving,
                _ => TransformMotion::AtRest,
            };
            let map = match self.map(link)? {
                Map::Translate(offset) => Matrix4::translation(offset.dx, offset.dy, 0.0),
                Map::Matrix(matrix) => matrix,
            };
            Some(GridStep::Map(map, motion))
        })
    }

    /// The map `link`, a step of this chain, applies; `None` for a step that
    /// maps nothing.
    pub(super) fn map(&self, link: &Link<'v>) -> Option<Map> {
        match *link {
            Link::Translate(offset) => Some(Map::Translate(offset)),
            Link::Matrix(layer) => Some(Map::of(layer)),
            Link::Resolved(index) | Link::Carried(index) | Link::Swung(index) => {
                Some(Map::Matrix(self.resolved[index]))
            }
            Link::Clip(..)
            | Link::Swept(_)
            | Link::Filter(..)
            | Link::Extent(_)
            | Link::Everywhere
            | Link::Popup(_)
            | Link::Hidden => None,
        }
    }
}

impl Map {
    /// What `layer` makes of the plane it holds: the renderer keeps no depth between
    /// layers (ADR-0437).
    pub(super) fn of(layer: &TransformLayer) -> Self {
        Self::Matrix(layer.transform().flattened())
    }

    /// `rect` mapped by this map, covered by a rect.
    pub(super) fn rect(self, rect: Rect<f64>) -> Reach {
        match self {
            Self::Translate(offset) => translated(rect, offset),
            Self::Matrix(matrix) => mapped(&matrix, rect),
        }
    }

    /// `ctm` followed, inward, by this map: `ctm · map`.
    pub(super) fn after(self, ctm: &mut Matrix4) {
        match self {
            Self::Translate(offset) => {
                // `ctm · translation(dx, dy)` changes only the translation
                // column: it becomes `ctm` applied to `(dx, dy, 0, 1)`.
                for row in 0..4 {
                    ctm.m[12 + row] += ctm.m[row] * offset.dx + ctm.m[4 + row] * offset.dy;
                }
            }
            Self::Matrix(matrix) => *ctm *= matrix,
        }
    }
}

/// When a chain of links is read, for the tracks on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Moment {
    /// At every time: what is inside a tracked transform lands anywhere its track takes it.
    /// What a version stores, and what a patch damages, holds whatever tick shows it.
    Any,
    /// At this one: each track is where [`TransformLayer::sample`] has it.
    At(TrackTime),
}

/// How `transform` maps what it holds at `moment`: what its track does to that from one place of
/// its motion, for a reader at any time, and the matrix at that place or time, `None` where it
/// is the layer's own at rest.
pub(super) fn standing(
    transform: &TransformLayer,
    moment: Moment,
) -> (Option<Sweep>, Option<Matrix4>) {
    match (transform.track(), moment) {
        (Some(track), Moment::At(at)) if !track.is_at_rest(at) => {
            (None, Some(transform.sample(at).0))
        }
        (Some(_), Moment::Any) => match transform.swept() {
            Some((sweep, there)) => (Some(sweep), there),
            None => (None, None),
        },
        _ => (None, None),
    }
}

/// The links `layer` puts between its parent's space and its children's at `moment`: its
/// map first, then what it does inside it. `follows` is the map a follower
/// resolved to, `None` for any other layer, and `at` the layer's entry, which
/// a filter's step names.
pub(super) fn layer_links<'v>(
    layer: &'v Layer,
    at: Option<Address>,
    follows: Option<Result<Matrix4, UnresolvedReason>>,
    moment: Moment,
    out: &mut Links<'v>,
) {
    match (layer, follows) {
        (Layer::Transform(transform), _) => {
            let (sweep, there) = standing(transform, moment);
            if let Some(sweep) = sweep {
                out.push(Link::Swept(sweep));
            }
            match there {
                None => out.push(Link::Matrix(transform)),
                Some(matrix) => {
                    let matrix = matrix.flattened();
                    let index = out.resolved.len();
                    out.resolved.push(matrix);
                    out.push(
                        if sweep.is_some() || transform.motion() == TransformMotion::AtRest {
                            // Read at any time, it is told from a place of its track; and a scroll stands on
                            // whole device pixels at each.
                            Link::Resolved(index)
                        } else if matrix.as_translation().is_some() {
                            Link::Carried(index)
                        } else {
                            Link::Swung(index)
                        },
                    );
                }
            }
        }
        (Layer::Follower(_), Some(Ok(transform))) => out.push_resolved(transform.flattened()),
        (Layer::Follower(_), _) => out.push(Link::Hidden),
        _ => {
            let offset = layer.local_translation();
            if offset != Offset::ZERO {
                out.push(Link::Translate(offset));
            }
        }
    }
    match layer {
        Layer::ClipRect(clip) if clip.is_clipping() => {
            out.push(Link::Clip(clip.bounds(), ClipEdges::Fitted));
        }
        Layer::ClipRRect(clip) if clip.is_clipping() => {
            out.push(Link::Clip(clip.bounds(), ClipEdges::Fitted));
        }
        Layer::ClipPath(clip) if clip.is_clipping() => {
            out.push(Link::Clip(clip.bounds(), ClipEdges::AsDrawn));
        }
        Layer::ClipSuperellipse(clip) if clip.is_clipping() => {
            out.push(Link::Clip(clip.bounds(), ClipEdges::Fitted));
        }
        Layer::ImageFilter(filter) => {
            out.push(Link::Filter(filter.filter(), at));
            if filter.filter().modifies_transparent_black() {
                out.push(Link::Everywhere);
            }
        }
        Layer::ColorFilter(filter) if filter.color_filter().modifies_transparent_black() => {
            out.push(Link::Everywhere);
        }
        // Its composite changes pixels its children never inked.
        Layer::Opacity(opacity) if opacity.composite().reaches_past_its_content() => {
            out.push(Link::Everywhere);
        }
        Layer::ShaderMask(_) | Layer::BackdropFilter(_) => match layer.bounds() {
            Some(bounds) => out.push(Link::Extent(bounds)),
            None => out.push(Link::Everywhere),
        },
        // Whatever the subtree draws, and wherever, can show anywhere on the mesh the scene
        // draws over its viewport and nowhere else: the extent makes every change reach the
        // whole viewport, and the clip, outside it, keeps it there (ADR-0438).
        Layer::MeshSurface(surface) => {
            out.push(Link::Clip(surface.viewport(), ClipEdges::AsDrawn));
            out.push(Link::Extent(surface.viewport()));
        }
        // Drawn on a surface of its own: this one shows nothing of it (ADR-0536 §5).
        Layer::Popup(popup) => out.push(Link::Popup(popup.page())),
        Layer::Crossing(plane) => {
            if let Some(over) = plane.over_its_parts() {
                out.parts.push((out.steps.len(), over));
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::IdMint;
    use flui_foundation::geometry::{DevicePixelRatio, Point, RRect, RSuperellipse, Size};
    use flui_painting::DisplayList;
    use flui_painting::paint::{
        BlendMode, Clip, ColorAdjustment, ColorFilter, ColorLut, ColorMatrix, FilterLength,
        FragmentProgram, Path, Shader, TileMode, UnitAmount,
    };
    use flui_painting::scene3d::MeshSurfaceId;
    use flui_painting::styling::{BoxDecoration, Color, MeshGradient};

    use super::super::reach::outset;
    use super::super::scope::Scope;
    use super::*;
    use crate::{
        AnnotatedRegionLayer, BackdropFilterLayer, ClipPathLayer, ClipRRectLayer, ClipRectLayer,
        ClipSuperellipseLayer, ColorFilterLayer, CrossingLayer, DecorationTrack, EffectReach,
        FollowerLayer, GroupComposite, ImageFilterLayer, LayerLink, LeaderLayer, MeshMotionLayer,
        MeshSurfaceLayer, MeshTrack, OffsetLayer, OpacityLayer, OverPopupsLayer, PictureLayer,
        PictureMotionLayer, PopupLayer, ShaderMaskLayer, Spring, SpringTrack, TrackSample,
        TrackTime, TransformTrack,
    };

    const BOX: Rect<f64> = Rect {
        min: Point::new(100.0, 100.0),
        max: Point::new(140.0, 140.0),
    };

    /// A layer's kind, by its place among all of them.
    fn kind(layer: &Layer) -> usize {
        match layer {
            Layer::Picture(_) => 0,
            Layer::ClipRect(_) => 1,
            Layer::ClipRRect(_) => 2,
            Layer::ClipPath(_) => 3,
            Layer::ClipSuperellipse(_) => 4,
            Layer::Offset(_) => 5,
            Layer::Transform(_) => 6,
            Layer::Opacity(_) => 7,
            Layer::ColorFilter(_) => 8,
            Layer::ImageFilter(_) => 9,
            Layer::ShaderMask(_) => 10,
            Layer::BackdropFilter(_) => 11,
            Layer::Leader(_) => 12,
            Layer::Follower(_) => 13,
            Layer::AnnotatedRegion(_) => 14,
            Layer::MeshSurface(_) => 15,
            Layer::Popup(_) => 16,
            Layer::OverPopups(_) => 17,
            Layer::MeshMotion(_) => 18,
            Layer::PictureMotion(_) => 19,
            Layer::Crossing(_) => 20,
        }
    }

    /// How wide a class is among the four.
    fn width(reach: EffectReach) -> u8 {
        match reach {
            EffectReach::Ink => 0,
            EffectReach::Near(_) => 1,
            EffectReach::Moved => 2,
            EffectReach::Everywhere => 3,
        }
    }

    /// The class of one link of `layer` (ADR-0447 §6).
    fn class(link: &Link<'_>) -> EffectReach {
        match *link {
            Link::Clip(..) => EffectReach::Ink,
            Link::Translate(_)
            | Link::Matrix(_)
            | Link::Swept(_)
            | Link::Resolved(_)
            | Link::Carried(_)
            | Link::Swung(_)
            | Link::Popup(_)
            | Link::Hidden => EffectReach::Moved,
            Link::Everywhere | Link::Extent(_) => EffectReach::Everywhere,
            Link::Filter(filter, _) => {
                let drawn = Scope::drawn(Reach::rect(BOX)).filtered(filter);
                match filter.local_reach() {
                    // It fills the device box around its input, which a turn above it widens.
                    _ if matches!(filter, ImageFilter::Program { .. }) => EffectReach::Moved,
                    Some(_) if drawn == Scope::drawn(Reach::rect(BOX)) => EffectReach::Ink,
                    Some(reach)
                        if drawn.local == Reach::rect(outset(BOX, reach.lengths().into())) =>
                    {
                        assert_eq!(drawn.kernel, reach.pixels(), "{filter:?}");
                        EffectReach::Near(reach)
                    }
                    _ => EffectReach::Moved,
                }
            }
        }
    }

    fn sliding() -> TransformLayer {
        let spring = Spring::try_with_damping_ratio(1.0, 400.0, 1.0).expect("a spring");
        let start = TrackTime::from_nanos(5_000_000);
        let track = SpringTrack::try_released(spring, start, TrackSample::resting(200.0), 0.0, 0.5)
            .expect("a spring track");
        TransformLayer::tracked(
            Matrix4::IDENTITY,
            TransformTrack::translation(track.into(), track.into()),
        )
    }

    /// The filters: a stage of each kind and of each tile mode, and a chain whose second stage is
    /// the wider.
    fn filters() -> Vec<ImageFilter> {
        let length = FilterLength::new(4.0);
        let blur = |mode| ImageFilter::blur_with_tile_mode(length, length, mode);
        let magnify = ImageFilter::try_magnify(Point::new(120.0, 120.0), 2.0).expect("a scale");
        let program = FragmentProgram::try_new(
            "still",
            "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> { return vec4<f32>(1.0); }",
            0,
        )
        .expect("a valid program");
        let table =
            |alpha: u8| {
                ColorLut::try_from_1d_rgba8(std::array::from_fn(|at| {
                    if at % 4 == 3 { alpha } else { 0 }
                }))
                .expect("a table")
            };
        let mut colouring = *ColorMatrix::identity().values();
        colouring[19] = 0.5;
        let colouring = ColorMatrix::new(colouring);
        vec![
            blur(TileMode::Decal),
            blur(TileMode::Clamp),
            blur(TileMode::Repeat),
            blur(TileMode::Mirror),
            ImageFilter::dilate(length),
            ImageFilter::erode(length),
            ImageFilter::Matrix(ColorMatrix::sepia()),
            ImageFilter::Matrix(colouring),
            ImageFilter::ColorAdjust(ColorAdjustment::Grayscale(UnitAmount::new(1.0))),
            ImageFilter::ColorAdjust(ColorAdjustment::Matrix(colouring)),
            ImageFilter::ColorLut(table(0)),
            ImageFilter::ColorLut(table(255)),
            magnify.clone(),
            ImageFilter::try_program(program.shader(), 8.0, 8.0).expect("a finite reach"),
            ImageFilter::Compose(vec![
                ImageFilter::Matrix(ColorMatrix::sepia()),
                blur(TileMode::Decal),
            ]),
            ImageFilter::Compose(vec![blur(TileMode::Decal), magnify]),
        ]
    }

    /// Every kind of layer, and each that has more than one class in each.
    fn layers() -> Vec<Layer> {
        let rounded = RRect::from_rect_circular(BOX, 4.0);
        let link = LayerLink::new();
        let moved = Offset::new(3.0, 0.0);
        let shaded = Shader::solid(Color::WHITE);
        let blur = ImageFilter::blur(FilterLength::new(4.0));
        let mut layers = vec![
            Layer::from(PictureLayer::new(DisplayList::new())),
            Layer::from(ClipRectLayer::new(BOX, Clip::HardEdge)),
            Layer::from(ClipRRectLayer::new(rounded, Clip::AntiAlias)),
            Layer::from(ClipPathLayer::new(Path::rectangle(BOX), Clip::AntiAlias)),
            Layer::from(ClipSuperellipseLayer::new(
                RSuperellipse::from_rect_circular(BOX, 4.0),
                Clip::AntiAlias,
            )),
            Layer::from(OffsetLayer::zero()),
            Layer::from(OffsetLayer::new(moved)),
            Layer::from(TransformLayer::at_rest(Matrix4::rotation_z(0.3))),
            Layer::from(sliding()),
            Layer::from(OpacityLayer::new(0.5)),
            Layer::from(OpacityLayer::with_offset(0.5, moved)),
            Layer::from(OpacityLayer::group(
                GroupComposite::new(1.0, BlendMode::DstIn),
                Offset::ZERO,
            )),
            Layer::from(ColorFilterLayer::new(ColorFilter::mode(
                Color::BLUE,
                BlendMode::SrcAtop,
            ))),
            Layer::from(ColorFilterLayer::new(ColorFilter::mode(
                Color::BLUE,
                BlendMode::Src,
            ))),
            Layer::from(ImageFilterLayer::with_offset(blur.clone(), moved)),
            Layer::from(ShaderMaskLayer::new(shaded, BlendMode::Modulate, BOX)),
            Layer::from(BackdropFilterLayer::new(blur, BlendMode::SrcOver, BOX)),
            Layer::from(LeaderLayer::new(link, Size::new(40.0, 40.0))),
            Layer::from(LeaderLayer::with_offset(link, Size::new(40.0, 40.0), moved)),
            Layer::from(FollowerLayer::new(link)),
            Layer::from(AnnotatedRegionLayer::new(BOX, Arc::new(1_u8))),
            Layer::from(MeshSurfaceLayer::new(MeshSurfaceId::mint(), BOX, BOX)),
            Layer::from(PopupLayer::new(IdMint::new().next().expect("an id"), BOX)),
            Layer::from(OverPopupsLayer),
            Layer::from(CrossingLayer::space()),
            Layer::from(MeshMotionLayer::new(MeshTrack::still(
                MeshGradient::try_even(2, [Color::RED; 4]).expect("two rows of two"),
            ))),
            Layer::from(PictureMotionLayer::decoration(
                DecorationTrack::still(BoxDecoration::with_color(Color::RED)),
                BOX,
                DevicePixelRatio::ONE,
            )),
        ];
        layers.extend(
            filters()
                .into_iter()
                .map(|filter| ImageFilterLayer::new(filter).into()),
        );
        layers
    }

    /// A walk that has placed no layer yet leaves a node out by `Layer::effect_reach`, and the
    /// scene culls and damages by the links: the first is the widest class of the second, for every
    /// kind of layer, stage of a filter and tile mode.
    #[test]
    fn effect_reach_is_the_coarse_form_of_each_layers_links() {
        let mut kinds = [false; 21];
        for layer in layers() {
            kinds[kind(&layer)] = true;
            let answers: &[_] = match layer {
                Layer::Follower(_) => &[
                    Some(Ok(Matrix4::translation(5.0, 0.0, 0.0))),
                    Some(Err(UnresolvedReason::Hidden)),
                ],
                _ => &[None],
            };
            for &follows in answers {
                let mut links = Links::new();
                layer_links(&layer, None, follows, Moment::Any, &mut links);
                let widest =
                    links
                        .steps()
                        .iter()
                        .map(class)
                        .fold(EffectReach::Ink, |widest, class| {
                            if width(class) > width(widest) {
                                class
                            } else {
                                widest
                            }
                        });
                // The links are of the window, and it shows its ink on a popup too.
                let widest = match layer {
                    Layer::OverPopups(_) => EffectReach::Moved,
                    _ => widest,
                };
                assert_eq!(layer.effect_reach(), widest, "{layer:?}");
            }
        }
        assert_eq!(kinds, [true; 21], "a kind of layer has no row");
    }
}
