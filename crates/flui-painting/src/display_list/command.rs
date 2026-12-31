//! `DrawCommand` — one recorded paint operation: the absolute transform it
//! was recorded under and the [`DrawOp`] itself, the closed vocabulary
//! `flui-engine` matches exhaustively when lowering to the GPU. Adding a variant is a
//! coordinated change in both crates: the engine's match has no wildcard,
//! so a new variant is a compile error there until its `render_*` arm
//! exists. Same shape and reason as `flui_layer::Layer`: a trait-object
//! command would be a `Box<dyn Drawable>` the backend cannot translate.

use std::fmt;
use std::sync::Arc;

use crate::{
    paint::{Image, Path},
    styling::{Color, MeshGradient},
};
use flui_foundation::NativeViewId;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Rect};

use super::payload::{
    self, ImageNineSlicePlacement, ImageRegionPlacement, NestedRRects, Payload, PayloadId,
    SpatialPlacement, SpriteAtlas, StoredPayload, TexturePlacement, VertexMesh,
};
use super::{
    AreaMesh, BlurSigma, BorderBand, BoxShadowSide, DrawnLines, GlyphFill, ShapedParagraph,
};
use super::{ColorFilter, ImageRepeat};
use crate::display_list::{BlendMode, Clip, ClipOp, Paint, PointMode, TextureId};

/// One recorded paint operation as a [`DisplayList`](super::DisplayList)
/// yields it: the transform it was recorded under and the operation.
///
/// The transform is absolute in the list's space (the full CTM at record),
/// so every command is self-describing: its bounds, a damage query and a
/// snapshot line all read one command without replaying state. Clips are
/// the one thing that scope: [`DrawOp::Save`]/[`DrawOp::Restore`] bracket
/// them. Commands that share the list's entry for their transform (one
/// recorded equal to the last entry reuses it) yield the same reference
/// (ADR-0306 §1, §5).
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct DrawCommand<'a> {
    /// The canvas transform at recording time.
    pub transform: &'a Matrix4,
    /// The operation.
    pub op: &'a DrawOp,
    /// The payloads of the list the command was read from, which the op's
    /// [`PayloadId`]s name.
    pub(crate) payloads: &'a [StoredPayload],
}

/// A command describes itself: its transform, its op and the one payload the
/// op names, never the rest of its list's buffer.
impl fmt::Debug for DrawCommand<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("DrawCommand");
        debug.field("transform", self.transform);
        match self.op.payload_index() {
            // The op prints with its id at position 0 and the payload beside
            // it, so the text names what is drawn, not where the list keeps
            // it. Such an op holds only `Arc`s and values, so its clone is
            // cheap; an op without a payload prints as it is.
            Some(index) => {
                let mut op = self.op.clone();
                op.map_payloads(|_| 0);
                debug
                    .field("op", &op)
                    .field("payload", &self.payloads.get(index))
            }
            None => debug.field("op", self.op).field("payload", &None::<()>),
        }
        .finish()
    }
}

impl<'a> DrawCommand<'a> {
    /// The payload `id` names: `id` is the one this command's op holds.
    ///
    /// # Panics
    ///
    /// If this command's op does not hold `id`; [`Self::try_payload`]
    /// answers `None` instead.
    #[must_use]
    #[expect(
        clippy::expect_used,
        reason = "the convenience twin of try_payload, for an id read from this command's own op"
    )]
    pub fn payload<T: Payload>(&self, id: PayloadId<T>) -> &'a T {
        self.try_payload(id)
            .expect("the id is the one this command's op holds; use try_payload for any other")
    }

    /// The payload `id` names, or `None` when this command's op does not hold
    /// `id`, as for an id copied from another command of this list. An id is
    /// a position in its own list's buffer, so one copied from another list
    /// that happens to name the same position is not told apart.
    #[must_use]
    pub fn try_payload<T: Payload>(&self, id: PayloadId<T>) -> Option<&'a T> {
        (self.op.payload_index() == Some(id.index()))
            .then(|| payload::lookup(self.payloads, id))
            .flatten()
    }

    /// The command with its own copy of every payload its op names, which
    /// outlives the list it was read from.
    ///
    /// # Panics
    ///
    /// Panics if `op` was replaced by one that names a payload position this
    /// command's list does not have.
    #[must_use]
    pub fn to_buf(&self) -> DrawCommandBuf {
        let mut payloads = Vec::new();
        let mut op = self.op.clone();
        op.map_payloads(|index| {
            payloads.push(self.payloads[index].clone());
            payloads.len() - 1
        });
        DrawCommandBuf {
            transform: *self.transform,
            op,
            payloads,
        }
    }
}

/// An owned [`DrawCommand`]: its transform, its operation and the payloads
/// the operation names. Its `op` is the one its payloads were copied for: an op
/// put in its place may name an entry of another position, which reads a
/// payload it was not recorded with or, in a bounds query, panics. It prints
/// as the [`DrawCommand`] it borrows out does.
#[derive(Clone)]
#[non_exhaustive]
pub struct DrawCommandBuf {
    /// The canvas transform at recording time.
    pub transform: Matrix4,
    /// The operation.
    pub op: DrawOp,
    payloads: Vec<StoredPayload>,
}

impl fmt::Debug for DrawCommandBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.command(), f)
    }
}

impl DrawCommandBuf {
    /// The payload `id` names: `id` is the one this command's op holds.
    ///
    /// # Panics
    ///
    /// If this command's op does not hold `id`; [`DrawCommand::try_payload`]
    /// answers `None` instead.
    #[must_use]
    pub fn payload<T: Payload>(&self, id: PayloadId<T>) -> &T {
        self.command().payload(id)
    }

    /// The command, borrowed.
    #[must_use]
    pub fn command(&self) -> DrawCommand<'_> {
        DrawCommand {
            transform: &self.transform,
            op: &self.op,
            payloads: &self.payloads,
        }
    }
}

/// The closed vocabulary of paint operations.
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "every backend and the recorder lower each op, and a `_` arm would drop paint"
)]
pub enum DrawOp {
    // === Clipping Commands ===
    /// Clip to a rectangle.
    ClipRect {
        /// Rectangle to clip to.
        rect: Rect<f64>,
        /// Set operation (Intersect or Difference).
        clip_op: ClipOp,
        /// Anti-aliasing behavior.
        clip_behavior: Clip,
    },

    /// Clip to a rounded rectangle.
    ClipRRect {
        /// Rounded rectangle to clip to.
        rrect: PayloadId<RRect>,
        /// Set operation (Intersect or Difference).
        clip_op: ClipOp,
        /// Anti-aliasing behavior.
        clip_behavior: Clip,
    },

    /// Clip to a rounded superellipse.
    ///
    /// Same shape carrier as [`Self::ClipRRect`]; the *intent* is the
    /// rounded-superellipse (iOS-squircle) corner curve, which has a
    /// smoother falloff than the elliptical arcs used by `RRect`. The engine
    /// clips to the squircle itself, never to the `RRect` built from the same
    /// outer rect and per-corner radii: that rrect is INSCRIBED in the
    /// squircle, so it would clip more, not less.
    ClipRSuperellipse {
        /// Rounded superellipse to clip to.
        rsuperellipse: PayloadId<RSuperellipse>,
        /// Set operation (Intersect or Difference).
        clip_op: ClipOp,
        /// Anti-aliasing behavior.
        clip_behavior: Clip,
    },

    /// Clip to an arbitrary path.
    ClipPath {
        /// Path to clip to.
        path: PayloadId<Path>,
        /// Set operation (Intersect or Difference).
        clip_op: ClipOp,
        /// Anti-aliasing behavior.
        clip_behavior: Clip,
    },

    // === Primitive Drawing Commands ===
    /// Draw a line.
    Line {
        /// Start point.
        p1: Point<f64>,
        /// End point.
        p2: Point<f64>,
        /// Paint style (color, stroke width, etc.).
        paint: Arc<Paint>,
    },

    /// Draw a rectangle.
    Rect {
        /// Rectangle to draw.
        rect: Rect<f64>,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Draw a rounded rectangle.
    RRect {
        /// Rounded rectangle to draw.
        rrect: PayloadId<RRect>,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Draw a rounded superellipse (`n = 4` squircle).
    RSuperellipse {
        /// Rounded superellipse to draw.
        rsuperellipse: PayloadId<RSuperellipse>,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Draw a circle.
    Circle {
        /// Center point.
        center: Point<f64>,
        /// Radius.
        radius: f64,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Draw an oval (ellipse).
    Oval {
        /// Bounding rectangle.
        rect: Rect<f64>,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Draw an arbitrary path.
    Path {
        /// Path to draw.
        path: PayloadId<Path>,
        /// Paint style.
        paint: Arc<Paint>,
    },

    // === Text ===
    /// Draw a shaped paragraph.
    ///
    /// The paragraph is what the recorder measured — `TextPainter::paint`
    /// hands over the very `Arc` its cache holds, built from the layout that
    /// gave its size — so what the engine rasterises is, by identity, what
    /// was laid out: line breaks, `max_lines`, the ellipsis, per-span faces.
    /// `fill` is what the text itself is painted with; a span with a fill of
    /// its own carries it in its runs (ADR-0509 §4).
    Paragraph {
        /// The shaped text.
        paragraph: Arc<ShapedParagraph>,
        /// Top-left of the paragraph's box.
        offset: Offset<f64>,
        /// What every glyph without a span fill of its own is painted with.
        fill: GlyphFill,
    },

    /// Draw the shadow a paragraph's glyphs cast (ADR-0309 §3): every
    /// glyph's coverage in `color`, a colour glyph's included and span
    /// colours ignored, blurred by `sigma`.
    ///
    /// `paragraph` holds the glyphs of the spans that cast this shadow,
    /// taken from the layout that measured the text; `offset` is the
    /// paragraph's top-left moved by the shadow's offset.
    ParagraphShadow {
        /// The glyphs that cast the shadow.
        paragraph: Arc<ShapedParagraph>,
        /// Top-left of the paragraph's box, moved by the shadow's offset.
        offset: Offset<f64>,
        /// The shadow's colour.
        color: Color,
        /// The blur, in logical pixels; zero is sharp.
        sigma: BlurSigma,
    },

    // === Image ===
    /// Draw an image.
    Image {
        /// Image.
        image: Image,
        /// Destination rectangle.
        dst: Rect<f64>,
        /// Optional paint (for tinting, etc.).
        paint: Option<Arc<Paint>>,
    },

    /// Draw a source texel region with fitted logical placement (ADR-0115).
    ImageRegion {
        /// Decoded image.
        image: Image,
        /// Where the source texels land.
        region: PayloadId<ImageRegionPlacement>,
        /// Optional RGB/alpha tint and framebuffer blend mode.
        paint: Option<Arc<Paint>>,
    },

    /// Draw an image with repeat (tiling).
    ImageRepeat {
        /// Image to tile.
        image: Image,
        /// Destination rectangle to fill.
        dst: Rect<f64>,
        /// How to repeat the image.
        repeat: ImageRepeat,
        /// Optional paint (for tinting, opacity, etc.).
        paint: Option<Arc<Paint>>,
    },

    /// Draw an image with 9-slice/9-patch scaling.
    ImageNineSlice {
        /// Image to draw.
        image: Image,
        /// Center slice and destination rectangle.
        placement: PayloadId<ImageNineSlicePlacement>,
        /// Optional paint (for tinting, opacity, etc.).
        paint: Option<Arc<Paint>>,
    },

    /// Draw an image with a color filter.
    ImageFiltered {
        /// Image to draw.
        image: Image,
        /// Destination rectangle.
        dst: Rect<f64>,
        /// Color filter to apply.
        filter: PayloadId<ColorFilter>,
        /// Optional paint (for additional effects).
        paint: Option<Arc<Paint>>,
    },

    // === Texture ===
    /// Draw a GPU texture referenced by ID.
    Texture {
        /// GPU texture identifier.
        texture_id: TextureId,
        /// Destination, optional source, filter quality and opacity.
        placement: PayloadId<TexturePlacement>,
    },

    /// Leave a hole where a view of the system shows through (ADR-0577): the pixels under
    /// `dst` go, alpha included, with the coverage of the clip and at the opacity of what holds
    /// the op. A frame that does not place the view draws nothing here.
    NativeView {
        /// The view.
        view: NativeViewId,
        /// Its box: the view's own space begins at its top left corner.
        dst: Rect<f64>,
    },

    // === Effects ===
    /// Draw a shadow.
    Shadow {
        /// Path casting shadow.
        path: PayloadId<Path>,
        /// Shadow color.
        color: Color,
        /// Elevation (blur amount).
        elevation: f64,
    },

    /// Draw the shadow of a box, cast outside it or inside its edge
    /// ([`BoxShadowSide`]): one silhouette at its own offset, blurred by one
    /// Gaussian, in `color` at its authored alpha.
    ///
    /// A path lifted by an elevation is [`DrawOp::Shadow`], whose offset, blur
    /// and alpha the elevation gives.
    BoxShadow {
        /// Outside, the shape the shadow is of, its spread already applied;
        /// inside, the box whose edge casts the shadow and cuts it.
        silhouette: PayloadId<RRect>,
        /// Which side of the box's edge the shadow falls on.
        side: BoxShadowSide,
        /// Shadow offset in logical pixels.
        offset: Offset<f64>,
        /// Gaussian blur standard deviation in logical pixels.
        sigma: BlurSigma,
        /// Shadow color.
        color: Color,
    },

    // === Gradient Drawing Commands ===

    // === Advanced Primitives ===
    /// Draw an arc segment.
    Arc {
        /// Bounding rectangle for the ellipse.
        rect: Rect<f64>,
        /// Start angle in radians.
        start_angle: f64,
        /// Sweep angle in radians.
        sweep_angle: f64,
        /// Whether to draw from center (pie slice) or just the arc.
        use_center: bool,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Draw difference between two rounded rectangles (ring/border).
    DRRect {
        /// The outer and inner rounded rectangles.
        rrects: PayloadId<NestedRRects>,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Draw the band of a border whose sides differ, over what is under it.
    Border {
        /// The band and the colour of each side.
        band: PayloadId<BorderBand>,
    },

    /// Draw a sequence of points.
    Points {
        /// Point drawing mode.
        mode: PointMode,
        /// Points to draw.
        points: Vec<Point<f64>>,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Draw custom vertices with optional colors and texture
    /// coordinates.
    Vertices {
        /// Vertex positions, optional colors/tex-coords, and triangle indices.
        mesh: PayloadId<VertexMesh>,
        /// How each vertex colour combines with the paint's shader.
        blend_mode: crate::paint::VertexBlendMode,
        /// Paint style.
        paint: Arc<Paint>,
    },

    /// Fill a box with a mesh gradient.
    MeshGradient {
        /// The box the units of the gradient's points span.
        rect: Rect<f64>,
        /// The points and their colours.
        mesh: PayloadId<MeshGradient>,
        /// Its alpha and its blend mode.
        paint: Arc<Paint>,
    },

    /// Draw lines that lie on the GPU, in one colour.
    LineMesh {
        /// The lines and how wide they are.
        lines: PayloadId<DrawnLines>,
        /// Their colour.
        color: Color,
    },

    /// Fill areas that lie on the GPU with one opaque colour.
    AreaMesh {
        /// The areas.
        areas: PayloadId<AreaMesh>,
        /// Their colour.
        color: Color,
    },

    /// Fill entire canvas with a color (respects clipping).
    Color {
        /// Color to fill with.
        color: Color,
        /// Blend mode.
        blend_mode: BlendMode,
    },

    /// Fill entire canvas with a Paint (color, shader, blend mode).
    Paint {
        /// Paint to fill with (color, shader, blend mode, etc.).
        paint: Arc<Paint>,
    },

    /// Draw multiple sprites from a texture atlas.
    Atlas {
        /// Source image (atlas texture).
        image: Image,
        /// Sprites, transforms, optional colors and blend mode.
        atlas: PayloadId<SpriteAtlas>,
        /// Optional paint for additional effects.
        paint: Option<Arc<Paint>>,
    },

    /// Draw a `3D-in-2D` PBR viewport (`Scene3d`) or `2D-in-3D` perspective
    /// card group (`CardScene3d`) into `dst`.
    Spatial {
        /// Logical destination viewport rectangle.
        dst: Rect<f64>,
        /// Stored 3D scene or 3D-projected 2D card group.
        spatial: PayloadId<SpatialPlacement>,
    },

    // === Layer Commands ===
    /// Save the current canvas state and create a new compositing
    /// layer.
    SaveLayer {
        /// Bounds of the layer (None = unbounded).
        bounds: Option<Rect<f64>>,
        /// Paint to apply when compositing the layer.
        paint: Arc<Paint>,
    },

    /// Restore the canvas state and composite the saved layer.
    RestoreLayer,

    /// Push the backend's transform + clip state.
    ///
    /// The counterpart to [`DrawOp::Restore`], and the plain-state
    /// sibling of [`DrawOp::SaveLayer`] — no offscreen target, no
    /// compositing, just a scope marker.
    ///
    /// It exists because a clip has to be *undoable*. `ClipRect`/`ClipRRect`
    /// and friends narrow the backend's current clip, and without a marker
    /// saying when that narrowing ends, a clip applied for one subtree keeps
    /// applying to every command recorded after it — including siblings that
    /// never asked to be clipped.
    Save,

    /// Pop the transform + clip state pushed by the matching
    /// [`DrawOp::Save`].
    ///
    /// Emitted by `Canvas::restore` for a plain `save()`. A `save_layer()` is
    /// closed by [`DrawOp::RestoreLayer`] instead — that path composites
    /// an offscreen target and manages its own state — so exactly one of the
    /// two is recorded per balanced pair, never both.
    Restore,
}

impl DrawOp {
    /// The entry of its list's payload buffer the op names, if it holds a
    /// payload; an op holds at most one.
    pub(crate) fn payload_index(&self) -> Option<usize> {
        match self {
            Self::ClipPath { path, .. } | Self::Path { path, .. } | Self::Shadow { path, .. } => {
                Some(path.index())
            }
            Self::ClipRRect { rrect, .. }
            | Self::RRect { rrect, .. }
            | Self::BoxShadow {
                silhouette: rrect, ..
            } => Some(rrect.index()),
            Self::ClipRSuperellipse { rsuperellipse, .. }
            | Self::RSuperellipse { rsuperellipse, .. } => Some(rsuperellipse.index()),
            Self::ImageRegion { region, .. } => Some(region.index()),
            Self::ImageNineSlice { placement, .. } => Some(placement.index()),
            Self::Texture { placement, .. } => Some(placement.index()),
            Self::Vertices { mesh, .. } => Some(mesh.index()),
            Self::MeshGradient { mesh, .. } => Some(mesh.index()),
            Self::LineMesh { lines, .. } => Some(lines.index()),
            Self::AreaMesh { areas, .. } => Some(areas.index()),
            Self::Atlas { atlas, .. } => Some(atlas.index()),
            Self::Spatial { spatial, .. } => Some(spatial.index()),
            Self::ImageFiltered { filter, .. } => Some(filter.index()),
            Self::DRRect { rrects, .. } => Some(rrects.index()),
            Self::Border { band } => Some(band.index()),
            Self::ClipRect { .. }
            | Self::Line { .. }
            | Self::Rect { .. }
            | Self::Circle { .. }
            | Self::Oval { .. }
            | Self::Paragraph { .. }
            | Self::ParagraphShadow { .. }
            | Self::Image { .. }
            | Self::NativeView { .. }
            | Self::ImageRepeat { .. }
            | Self::Arc { .. }
            | Self::Points { .. }
            | Self::Color { .. }
            | Self::Paint { .. }
            | Self::SaveLayer { .. }
            | Self::RestoreLayer
            | Self::Save
            | Self::Restore => None,
        }
    }

    /// Moves each payload id the op holds to the index `map` gives for it,
    /// in the order the op's fields hold them.
    pub(crate) fn map_payloads(&mut self, mut map: impl FnMut(usize) -> usize) {
        match self {
            Self::ClipPath { path, .. } | Self::Path { path, .. } | Self::Shadow { path, .. } => {
                *path = PayloadId::at(map(path.index()));
            }
            Self::ClipRRect { rrect, .. }
            | Self::RRect { rrect, .. }
            | Self::BoxShadow {
                silhouette: rrect, ..
            } => {
                *rrect = PayloadId::at(map(rrect.index()));
            }
            Self::ClipRSuperellipse { rsuperellipse, .. }
            | Self::RSuperellipse { rsuperellipse, .. } => {
                *rsuperellipse = PayloadId::at(map(rsuperellipse.index()));
            }
            Self::ImageRegion { region, .. } => *region = PayloadId::at(map(region.index())),
            Self::ImageNineSlice { placement, .. } => {
                *placement = PayloadId::at(map(placement.index()));
            }
            Self::Texture { placement, .. } => {
                *placement = PayloadId::at(map(placement.index()));
            }
            Self::Vertices { mesh, .. } => *mesh = PayloadId::at(map(mesh.index())),
            Self::MeshGradient { mesh, .. } => *mesh = PayloadId::at(map(mesh.index())),
            Self::LineMesh { lines, .. } => *lines = PayloadId::at(map(lines.index())),
            Self::AreaMesh { areas, .. } => *areas = PayloadId::at(map(areas.index())),
            Self::Atlas { atlas, .. } => *atlas = PayloadId::at(map(atlas.index())),
            Self::Spatial { spatial, .. } => *spatial = PayloadId::at(map(spatial.index())),
            Self::ImageFiltered { filter, .. } => *filter = PayloadId::at(map(filter.index())),
            Self::DRRect { rrects, .. } => *rrects = PayloadId::at(map(rrects.index())),
            Self::Border { band } => *band = PayloadId::at(map(band.index())),
            Self::ClipRect { .. }
            | Self::Line { .. }
            | Self::Rect { .. }
            | Self::Circle { .. }
            | Self::Oval { .. }
            | Self::Paragraph { .. }
            | Self::ParagraphShadow { .. }
            | Self::Image { .. }
            | Self::NativeView { .. }
            | Self::ImageRepeat { .. }
            | Self::Arc { .. }
            | Self::Points { .. }
            | Self::Color { .. }
            | Self::Paint { .. }
            | Self::SaveLayer { .. }
            | Self::RestoreLayer
            | Self::Save
            | Self::Restore => {}
        }
    }
}
