//! The steps between two spaces, as a footprint crosses them outward: a chain of them and the
//! map each one applies.

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_painting::paint::ImageFilter;
use smallvec::SmallVec;

use super::followers::Unresolved;
use super::reach::{Reach, mapped, translated};
use crate::damage::sweep::Sweep;
use crate::layer::{Layer, Motion, TransformLayer};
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
    /// The inner space's map into the outer one, a follower's: the resolved
    /// map at this index of its chain.
    Resolved(usize),
    /// Nothing inside lands outside this rect of the inner space.
    Clip(Rect<f64>),
    /// What is inside lands moved by any offset of this rect in the outer space: what a track
    /// above it can still do to the place it rests at (ADR-0530 §2).
    Swept(Sweep),
    /// What is inside spreads or moves as the filter sends it. The filter's
    /// entry in its version, `None` for one read from its layer alone.
    Filter(&'v ImageFilter, Option<Address>),
    /// The effect itself changes this rect of the inner space.
    Extent(Rect<f64>),
    /// The effect itself changes every pixel the clips outside it allow.
    Everywhere,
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
                if layer.motion() == Motion::Moving
                    && layer.transform().flattened().as_translation().is_some() =>
            {
                1.0
            }
            _ => 0.0,
        }
    }
}

/// A chain of steps, outermost first, and the follower maps its
/// [`Link::Resolved`] steps name.
#[derive(Debug, Clone, Default)]
pub(crate) struct Links<'v> {
    steps: SmallVec<[Link<'v>; 16]>,
    resolved: SmallVec<[Matrix4; 1]>,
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
    }

    /// The steps, outermost first.
    pub(super) fn steps(&self) -> &[Link<'v>] {
        &self.steps
    }

    pub(crate) fn push(&mut self, link: Link<'v>) {
        self.steps.push(link);
    }

    /// Appends a follower's resolved map.
    pub(super) fn push_resolved(&mut self, map: Matrix4) {
        self.steps.push(Link::Resolved(self.resolved.len()));
        self.resolved.push(map);
    }

    /// The map `link`, a step of this chain, applies; `None` for a step that
    /// maps nothing.
    pub(super) fn map(&self, link: &Link<'v>) -> Option<Map> {
        match *link {
            Link::Translate(offset) => Some(Map::Translate(offset)),
            Link::Matrix(layer) => Some(Map::of(layer)),
            Link::Resolved(index) => Some(Map::Matrix(self.resolved[index])),
            Link::Clip(_)
            | Link::Swept(_)
            | Link::Filter(..)
            | Link::Extent(_)
            | Link::Everywhere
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

/// The links `layer` puts between its parent's space and its children's at `moment`: its
/// map first, then what it does inside it. `follows` is the map a follower
/// resolved to, `None` for any other layer, and `at` the layer's entry, which
/// a filter's step names.
pub(super) fn layer_links<'v>(
    layer: &'v Layer,
    at: Option<Address>,
    follows: Option<Result<Matrix4, Unresolved>>,
    moment: Moment,
    out: &mut Links<'v>,
) {
    match (layer, follows) {
        (Layer::Transform(transform), _) => {
            // The matrix is the one the track rests at, and the track moves it in the space
            // outside: by the way left at a moment, or by any offset of its whole motion.
            if let Some(track) = transform.track() {
                match moment {
                    Moment::Any => out.push(Link::Swept(Sweep::of(track))),
                    Moment::At(at) if track.is_settled(at) => {}
                    Moment::At(at) => {
                        out.push(Link::Translate(track.offset_at(at) - track.rest()));
                    }
                }
            }
            out.push(Link::Matrix(transform));
        }
        (Layer::Follower(_), Some(Ok(transform))) => out.push_resolved(transform),
        (Layer::Follower(_), _) => out.push(Link::Hidden),
        _ => {
            let offset = layer.local_translation();
            if offset != Offset::ZERO {
                out.push(Link::Translate(offset));
            }
        }
    }
    match layer {
        Layer::ClipRect(clip) if clip.is_clipping() => out.push(Link::Clip(clip.bounds())),
        Layer::ClipRRect(clip) if clip.is_clipping() => out.push(Link::Clip(clip.bounds())),
        Layer::ClipPath(clip) if clip.is_clipping() => out.push(Link::Clip(clip.bounds())),
        Layer::ClipSuperellipse(clip) if clip.is_clipping() => {
            out.push(Link::Clip(clip.bounds()));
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
        Layer::Opacity(opacity)
            if !opacity.blend().keeps_destination_under_transparent_source() =>
        {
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
            out.push(Link::Clip(surface.viewport()));
            out.push(Link::Extent(surface.viewport()));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::geometry::{Point, RRect, RSuperellipse, Size};
    use flui_painting::DisplayList;
    use flui_painting::paint::{
        BlendMode, Clip, ColorAdjustment, ColorFilter, ColorLut, ColorMatrix, FilterLength,
        FragmentProgram, Path, Shader, TileMode, UnitAmount,
    };
    use flui_painting::scene3d::MeshSurfaceId;
    use flui_painting::styling::Color;

    use super::super::reach::outset;
    use super::super::scope::Scope;
    use super::*;
    use crate::{
        AnnotatedRegionLayer, BackdropFilterLayer, ClipPathLayer, ClipRRectLayer, ClipRectLayer,
        ClipSuperellipseLayer, ColorFilterLayer, EffectReach, FollowerLayer, ImageFilterLayer,
        LayerLink, LeaderLayer, MeshSurfaceLayer, OffsetLayer, OpacityLayer, PictureLayer,
        ShaderMaskLayer, Spring, SpringTrack, TrackSample, TrackTime, TransformTrack,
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
    fn class(link: &Link<'_>, layer: &Layer) -> EffectReach {
        match *link {
            Link::Clip(_) => EffectReach::Ink,
            Link::Translate(_) | Link::Matrix(_) | Link::Resolved(_) | Link::Hidden => {
                EffectReach::Moved
            }
            // Nothing bounds where a track carries the ink, and one of no ink shows nothing.
            Link::Everywhere if matches!(layer, Layer::Transform(_)) => EffectReach::Moved,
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
            Layer::from(OpacityLayer::with_blend(
                1.0,
                Offset::ZERO,
                BlendMode::DstIn,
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
        let mut kinds = [false; 16];
        for layer in layers() {
            kinds[kind(&layer)] = true;
            let answers: &[_] = match layer {
                Layer::Follower(_) => &[
                    Some(Ok(Matrix4::translation(5.0, 0.0, 0.0))),
                    Some(Err(Unresolved::Hidden)),
                ],
                _ => &[None],
            };
            for &follows in answers {
                let mut links = Links::new();
                layer_links(&layer, None, follows, &mut links);
                let widest = links.steps().iter().map(|link| class(link, &layer)).fold(
                    EffectReach::Ink,
                    |widest, class| {
                        if width(class) > width(widest) {
                            class
                        } else {
                            widest
                        }
                    },
                );
                assert_eq!(layer.effect_reach(), widest, "{layer:?}");
            }
        }
        assert_eq!(kinds, [true; 16], "a kind of layer has no row");
    }
}
