//! The walk the contrast rule reads a frame with: every text the scene paints, in paint order,
//! with the colour painted behind it, or why that colour is not known.
//!
//! The scene is walked as the raster side draws it (`flui-engine`'s `walk_scene`): a node at its
//! placement, each effect entry's layer over the entries under it, each chunk's commands in
//! order, each slot's child node where it stands. Geometry stays in the logical pixels the frame
//! was laid out in: the walk leaves out the layer that scales the frame to the device pixels it
//! was painted at, so the ratio the pipeline holds now plays no part. Each paint is kept as the
//! region it may touch and, for a solid fill, the region it surely covers; a text's backdrop is
//! read back from the paints before it, and what is painted over it from the paints after it
//! (module docs of [`super`]).
//!
//! Regions are under-approximated where they must cover and over-approximated where they may
//! touch: a rounded rectangle surely covers its two bands clear of the corners, a clip by a path,
//! a superellipse or a difference surely leaves nothing, a save layer's bounds clip what it
//! holds, and a paint whose extent the walk does not compute may touch everything its clip
//! leaves. A paint that changes what is already painted (a backdrop filter, a save layer that
//! composites with another blend mode than source-over) touches its whole region. So an unknown
//! shape can make a text not checked, never judged against the wrong colour.

use flui_foundation::RenderId;
use flui_foundation::ShortSort as _;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Rect};
use flui_layer::{Chunk, Entry, EntryAddress, EntryIndex, Layer, SceneNodeId, SceneVersion};
use flui_painting::DrawnLines;
use flui_painting::paint::{BlendMode, ClipOp, Paint, PaintStyle};
use flui_painting::styling::Color;
use flui_painting::{BoxShadowSide, DamageExtent, DrawOp, GlyphFill, ShapedParagraph, ShapedRun};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::ContrastUnknown;
use crate::pipeline::popup_placement;

/// Rectangles closer than this, in logical pixels, are the same edge: a fill that covers a
/// text up to rounding still covers it, and two that only touch do not overlap.
const EDGE_EPSILON: f64 = 1e-6;

/// The most rectangles a clip keeps as the region it surely leaves. Nested rounded clips
/// multiply the bands; past this the smallest are dropped, which only shrinks what is surely
/// covered.
const MAX_SURE_RECTS: usize = 8;

/// How far past its path a shadow may darken, per unit of elevation, in logical pixels: a
/// generous bound on the blur a shadow of that elevation spreads.
const SHADOW_SPREAD_PER_ELEVATION: f64 = 4.0;

/// How far past its glyphs' box a text shadow, or past its silhouette a box shadow or a blurred
/// shape, may darken, per unit of blur sigma: three sigma hold all but a negligible part of a
/// Gaussian.
const SHADOW_SPREAD_PER_SIGMA: f64 = 3.0;

/// Whether a paragraph's spans are bold for the large-text threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Boldness {
    /// Every span was shaped at weight 700 or more.
    Bold,
    /// No span was.
    Regular,
    /// Some were and some were not.
    Mixed,
}

/// One glyph run of a painted text.
#[derive(Debug, Clone, Copy)]
pub(super) struct RunFacts {
    /// The colour its glyphs paint in, `None` for a gradient.
    pub(super) color: Option<Color>,
    /// Its font size in logical pixels, with the scale it is painted under.
    pub(super) font_size: f64,
}

/// The colours a text is read against.
#[derive(Debug, Clone)]
pub(super) struct Backdrop {
    /// The opaque colour painted behind the text.
    pub(super) behind: Color,
    /// The translucent solid fills painted over the text after it, each covering its whole
    /// box, in paint order: they tint its glyphs and its background alike.
    pub(super) over: Vec<Color>,
}

impl Backdrop {
    /// `color`, painted over what is behind the text, with the fills over it composited on.
    pub(super) fn shown(&self, color: Color) -> Color {
        self.over
            .iter()
            .fold(color, |below, above| above.blend_over(below))
    }
}

/// One text the frame paints, and what is painted behind and over it.
#[derive(Debug, Clone)]
pub(super) struct PaintedText {
    pub(super) painter: RenderId,
    pub(super) text: String,
    pub(super) runs: Vec<RunFacts>,
    pub(super) bold: Boldness,
    /// The colours the text is read against, or why they are not known.
    pub(super) backdrop: Result<Backdrop, ContrastUnknown>,
    /// The part of its box its clips may leave, in logical pixels.
    shown: Rect<f64>,
    /// How many paints the walk had kept once it kept this text's own: the paints after it
    /// start there.
    after: usize,
}

/// Every text the frame `frame` of `version` paints, in paint order, in the logical pixels the
/// frame was laid out in. `None` when `version` holds no node `frame`.
pub(super) fn painted_texts(
    version: &SceneVersion,
    frame: SceneNodeId,
) -> Option<Vec<PaintedText>> {
    let mut walk = Walk::over(version, frame)?;
    walk.run(frame, Scope::window());
    let Walk {
        paints, mut texts, ..
    } = walk;
    for text in &mut texts {
        if let Ok(backdrop) = &mut text.backdrop {
            match painted_over(&paints[text.after..], &text.shown) {
                Ok(over) => backdrop.over = over,
                Err(why) => text.backdrop = Err(why),
            }
        }
    }
    Some(texts)
}

/// What one render object draws itself, in the logical pixels the frame was laid out in, whole
/// where a clip leaves a part of it. A shadow and a blurred shape are no part of it: they run out
/// past the thing they are cast by. Neither is what is drawn in no colour.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct PaintedBounds {
    /// The box of its shapes and pictures.
    shapes: Option<Rect<f64>>,
    /// The box of its lines of text, as wide as the letters on them.
    lines: Option<Rect<f64>>,
    /// From the capitals to the baseline of its text ([`ShapedParagraph::letters`]), where its faces
    /// tell a capital's height.
    pub(crate) letters: Option<Rect<f64>>,
    /// Whether it paints over all that a clip leaves, whose bounds no command tells.
    pub(crate) floods: bool,
    /// Which object began to draw before which: the lower one first, so what a later one draws lies over it.
    pub(crate) place: usize,
    /// How many window pixels a pixel of its text takes from top to bottom; `None` where the text is shown
    /// turned or mirrored.
    pub(crate) upright: Option<f64>,
}

impl PaintedBounds {
    /// Whether it draws text.
    pub(crate) fn is_text(&self) -> bool {
        self.lines.is_some()
    }

    /// The box of what it draws: of its text where it has one, whose underlines and highlights are
    /// a part of it.
    pub(crate) fn rect(&self) -> Option<Rect<f64>> {
        self.lines.or(self.shapes)
    }
}

/// What each render object of the frame `frame` of `version` draws, popups included; an object that
/// draws nothing is not there. `None` when `version` holds no node `frame`.
pub(crate) fn drawn_by_each(
    version: &SceneVersion,
    frame: SceneNodeId,
) -> Option<FxHashMap<RenderId, PaintedBounds>> {
    let mut walk = Walk::over(version, frame)?;
    walk.reads = Reads::Drawings;
    walk.run(frame, Scope::window());
    let mut drawn = walk.drawn;
    drawn.retain(|_, drawn| drawn.floods || drawn.rect().is_some());
    Some(drawn)
}

/// How much taller `transform` shows what it leaves upright; `None` for one that turns, slants or mirrors.
fn upright_height(transform: &Matrix4) -> Option<f64> {
    let [across, slant_down, slant_across, down] = [
        transform.m[0],
        transform.m[1],
        transform.m[4],
        transform.m[5],
    ];
    let is_upright =
        across > 0.0 && down > 0.0 && slant_down.abs() < 1e-6 && slant_across.abs() < 1e-6;
    is_upright.then_some(down)
}

/// `rect` and `other` together, a missing one aside.
fn joined(rect: Option<Rect<f64>>, other: Option<Rect<f64>>) -> Option<Rect<f64>> {
    match (rect, other) {
        (Some(rect), Some(other)) => Some(rect.union(&other)),
        (one, other) => one.or(other),
    }
}

/// The translucent solid fills among `after` that cover the whole of `rect`, in paint order;
/// [`ContrastUnknown::PaintedOver`] when anything else painted after a text touches its box.
fn painted_over(after: &[PaintReport], rect: &Rect<f64>) -> Result<Vec<Color>, ContrastUnknown> {
    let mut over = Vec::new();
    for paint in after.iter().filter(|paint| paint.touches(rect)) {
        match &paint.mark {
            Mark::Solid { color, sure, .. } if !color.is_opaque() && sure.holds(rect) => {
                over.push(*color);
            }
            // An opaque fill hides the text; anything else changes part of what shows.
            _ => return Err(ContrastUnknown::PaintedOver),
        }
    }
    Ok(over)
}

/// What paint under a scope reaches the screen as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Effect {
    /// As recorded.
    Resolved,
    /// Changed by a layer the walk does not resolve (opacity, a colour filter, a shader mask),
    /// inside the extent it was recorded with.
    Unresolved,
    /// Changed and spread past its recorded extent (an image filter's blur).
    Spread,
}

impl Effect {
    fn unresolved(self) -> Self {
        match self {
            Self::Resolved | Self::Unresolved => Self::Unresolved,
            Self::Spread => Self::Spread,
        }
    }
}

/// What a clip surely leaves, or a solid fill surely covers, whole.
#[derive(Debug, Clone)]
enum Cover {
    /// The whole plane.
    Plane,
    /// The union of these rectangles; none for nothing.
    Rects(SmallVec<[Rect<f64>; 4]>),
}

impl Cover {
    /// This cover inside the union `rects`.
    fn within(&self, rects: &[Rect<f64>]) -> Self {
        match self {
            Self::Plane => Self::Rects(rects.iter().copied().collect::<SmallVec<[Rect<f64>; 4]>>()),
            Self::Rects(own) => Self::Rects(intersect_unions(own, rects)),
        }
    }

    /// Whether some part of the cover holds the whole of `rect`.
    fn holds(&self, rect: &Rect<f64>) -> bool {
        match self {
            Self::Plane => true,
            Self::Rects(rects) => rects
                .iter()
                .any(|own| own.inflate(EDGE_EPSILON, EDGE_EPSILON).contains_rect(rect)),
        }
    }
}

/// The region a clip leaves: where paint may show, and where it surely shows.
#[derive(Debug, Clone)]
struct Clip {
    /// The bounding box of what the clip leaves; `None` for no clip.
    may: Option<Rect<f64>>,
    /// What the clip surely leaves whole.
    sure: Cover,
    /// A shape the walk does not resolve narrowed it (a path, a superellipse, a difference, a
    /// rectangle under a transform that does not keep rectangles), so what it leaves is known
    /// only by its bounding box.
    unresolved_shape: bool,
}

impl Clip {
    fn everywhere() -> Self {
        Self {
            may: None,
            sure: Cover::Plane,
            unresolved_shape: false,
        }
    }

    /// The clip narrowed by `region` with `op`.
    fn narrowed(&self, region: &Region, op: ClipOp) -> Self {
        match op {
            ClipOp::Intersect => Self {
                may: Some(match self.may {
                    Some(may) => overlap(&may, &region.may),
                    None => region.may,
                }),
                sure: self.sure.within(&region.sure),
                unresolved_shape: self.unresolved_shape || !region.exact,
            },
            // What a difference leaves is not a rectangle: nothing of it is surely left.
            ClipOp::Difference => Self {
                may: self.may,
                sure: Cover::Rects(SmallVec::new()),
                unresolved_shape: true,
            },
        }
    }

    /// `rect` inside what the clip may leave; `None` when nothing of it shows.
    fn shown(&self, rect: Rect<f64>) -> Option<Rect<f64>> {
        let shown = match self.may {
            Some(may) => overlap(&may, &rect),
            None => rect,
        };
        (!shown.is_empty()).then_some(shown)
    }
}

/// A shape's extent: the box it may touch and the rectangles it surely covers.
#[derive(Debug, Clone)]
struct Region {
    may: Rect<f64>,
    sure: SmallVec<[Rect<f64>; 2]>,
    /// The walk resolves the shape: a rectangle or a rounded one under a transform that keeps
    /// rectangles. Otherwise only its bounding box is known.
    exact: bool,
}

impl Region {
    /// `rect` under `transform`: exact when the transform keeps rectangles rectangles.
    fn of_rect(transform: &Matrix4, rect: Rect<f64>) -> Self {
        let may = transform.transform_rect(&rect);
        let exact = keeps_rects(transform);
        let mut sure = SmallVec::new();
        if exact {
            sure.push(may);
        }
        Self { may, sure, exact }
    }

    /// `rrect` under `transform`: the box may be touched, and the two bands clear of the corners it
    /// is drawn with ([`RRect::normalized`]) are surely covered.
    fn of_rrect(transform: &Matrix4, rrect: &RRect) -> Self {
        let rect = rrect.rect;
        let may = transform.transform_rect(&rect);
        let exact = keeps_rects(transform);
        let mut sure = SmallVec::new();
        if exact {
            let rrect = rrect.normalized();
            let left = rrect.top_left.x.max(rrect.bottom_left.x).max(0.0);
            let right = rrect.top_right.x.max(rrect.bottom_right.x).max(0.0);
            let top = rrect.top_left.y.max(rrect.top_right.y).max(0.0);
            let bottom = rrect.bottom_left.y.max(rrect.bottom_right.y).max(0.0);
            for band in [
                Rect::from_ltrb(
                    rect.left() + left,
                    rect.top(),
                    rect.right() - right,
                    rect.bottom(),
                ),
                Rect::from_ltrb(
                    rect.left(),
                    rect.top() + top,
                    rect.right(),
                    rect.bottom() - bottom,
                ),
            ] {
                if !band.is_empty() {
                    sure.push(transform.transform_rect(&band));
                }
            }
        }
        Self { may, sure, exact }
    }

    /// A shape known only by its bounding box `rect`: nothing of it is surely covered.
    fn of_bounds(transform: &Matrix4, rect: Rect<f64>) -> Self {
        Self {
            may: transform.transform_rect(&rect),
            sure: SmallVec::new(),
            exact: false,
        }
    }
}

/// The transform, clip and effect paint at one point of the walk is under.
#[derive(Debug, Clone)]
struct Scope {
    /// From the space paint is recorded in to the window's logical pixels.
    transform: Matrix4,
    clip: Clip,
    effect: Effect,
}

impl Scope {
    /// The window's own: nothing moved, clipped or changed.
    fn window() -> Self {
        Self {
            transform: Matrix4::IDENTITY,
            clip: Clip::everywhere(),
            effect: Effect::Resolved,
        }
    }
}

/// What one paint did, as the backdrop read sees it.
#[derive(Debug)]
struct PaintReport {
    /// What it may touch; `None` for anywhere.
    may: Option<Rect<f64>>,
    mark: Mark,
}

/// What a paint leaves where it may touch.
#[derive(Debug)]
enum Mark {
    /// One colour, composited source-over, over what it surely covers.
    Solid {
        color: Color,
        sure: Cover,
        /// What it surely covers was narrowed by a shape the walk does not resolve: a text it
        /// does not surely cover is [`ContrastUnknown::UnresolvedEffect`].
        unresolved_shape: bool,
    },
    /// Anything else, and why a text it touches cannot be judged.
    Other(ContrastUnknown),
}

impl PaintReport {
    fn touches(&self, rect: &Rect<f64>) -> bool {
        self.may
            .is_none_or(|may| may.overlaps(&rect.inflate(-EDGE_EPSILON, -EDGE_EPSILON)))
    }
}

/// An effect entry the walk opened, and the scope it opened over.
struct Open {
    entry: EntryIndex,
    before: Scope,
    /// Whether its subtree draws: a follower with no leader draws nothing.
    entered: bool,
}

/// One frame of the walk's own stack.
enum Visit {
    /// A node, entered at its placement under the scope where its slot stands.
    Node(SceneNodeId, Scope),
    /// The rest of a node's entries from `next`, under the effects `open`.
    Entries {
        node: SceneNodeId,
        next: usize,
        open: Vec<Open>,
        scope: Scope,
    },
}

/// What a walk is for: what the other reads is not worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reads {
    /// The texts of the window and what is painted behind them. A popup's have no backdrop to read,
    /// being on another surface.
    Backdrops,
    /// What each render object draws, popups included.
    Drawings,
}

struct Walk<'v> {
    version: &'v SceneVersion,
    /// The frame's own layer that scales it to device pixels, which the walk leaves out.
    device_scale: Option<EntryAddress>,
    /// Every paint so far, in paint order.
    paints: Vec<PaintReport>,
    texts: Vec<PaintedText>,
    /// What each render object draws.
    drawn: FxHashMap<RenderId, PaintedBounds>,
    /// Whose commands are read.
    owner: Option<RenderId>,
    /// What it is walked for.
    reads: Reads,
}

impl<'v> Walk<'v> {
    /// A walk over the frame `frame` of `version`; `None` when it holds no such node.
    fn over(version: &'v SceneVersion, frame: SceneNodeId) -> Option<Self> {
        // `PipelineOwner::paint_frame` pushes the frame's first effect: an offset at a ratio of 1,
        // a scale to the device pixels it was painted at otherwise. Left out, the frame's geometry
        // stays in logical pixels whatever ratio the pipeline holds now.
        let device_scale = version
            .node(frame)?
            .content()
            .effect_layers()
            .next()
            .filter(|(_, layer)| matches!(layer, Layer::Offset(_) | Layer::Transform(_)))
            .map(|(entry, _)| EntryAddress { node: frame, entry });
        Some(Self {
            version,
            device_scale,
            paints: Vec::new(),
            texts: Vec::new(),
            drawn: FxHashMap::default(),
            owner: None,
            reads: Reads::Backdrops,
        })
    }
}

impl Walk<'_> {
    /// Keeps `rect` as a part of what the object whose commands are read draws.
    fn drew(&mut self, rect: Rect<f64>) {
        if self.reads == Reads::Drawings
            && let Some(owner) = self.owner
            && rect.is_finite()
            && !rect.is_empty()
        {
            let drawn = self.drawn_by(owner);
            drawn.shapes = joined(drawn.shapes, Some(rect));
        }
    }

    /// What `owner` draws so far, in its place among those that draw something.
    fn drawn_by(&mut self, owner: RenderId) -> &mut PaintedBounds {
        let place = self.drawn.len();
        self.drawn.entry(owner).or_insert_with(|| PaintedBounds {
            place,
            ..PaintedBounds::default()
        })
    }

    /// Keeps the text `paragraph` as [`Self::drew`] keeps a shape; a blank one draws nothing.
    fn wrote(&mut self, paragraph: &ShapedParagraph, offset: Offset, transform: &Matrix4) {
        let lines = text_box(paragraph, offset);
        let Some(owner) = self.owner.filter(|_| !paragraph.text().trim().is_empty()) else {
            return;
        };
        let (lines, letters) = match paragraph.letters() {
            // A text laid out wider than its words stands where its alignment puts them.
            Some(letters) => (
                Rect::from_ltrb(
                    letters.left + offset.dx,
                    lines.top(),
                    letters.right + offset.dx,
                    lines.bottom(),
                ),
                letters.rect().map(|rect| rect.translate_offset(offset)),
            ),
            None => (lines, None),
        };
        let place = |rect: Rect<f64>| {
            let rect = transform.transform_rect(&rect);
            (rect.is_finite() && !rect.is_empty()).then_some(rect)
        };
        let drawn = self.drawn_by(owner);
        drawn.upright = upright_height(transform);
        drawn.lines = joined(drawn.lines, place(lines));
        drawn.letters = joined(drawn.letters, letters.and_then(place));
    }
}

impl Walk<'_> {
    /// Walks the node `frame` and everything under it. A version's slots form a tree
    /// (`SceneOwner::apply` refuses a cycle and a second parent), so each node is entered once,
    /// and the walk keeps its own stack, so a deep scene does not grow the thread's.
    fn run(&mut self, frame: SceneNodeId, root: Scope) {
        let mut stack = vec![Visit::Node(frame, root)];
        while let Some(visit) = stack.pop() {
            match visit {
                Visit::Node(id, mut scope) => {
                    let Some(node) = self.version.node(id) else {
                        continue;
                    };
                    let offset = node.placement().offset();
                    scope.transform *= Matrix4::translation(offset.dx, offset.dy, 0.0);
                    stack.push(Visit::Entries {
                        node: id,
                        next: 0,
                        open: Vec::new(),
                        scope,
                    });
                }
                Visit::Entries {
                    node: id,
                    next,
                    mut open,
                    mut scope,
                } => {
                    let Some(node) = self.version.node(id) else {
                        continue;
                    };
                    let content = node.content();
                    let entries = content.entries();
                    let mut position = next;
                    while let Some(entry) = entries.get(position) {
                        let index = EntryIndex::try_from(position)
                            .expect("BUG: a boundary's entries are indexed by u32");
                        position += 1;
                        // An effect's scope is contiguous: an entry whose parent is not the
                        // innermost open effect closes the effects above its parent.
                        while let Some(top) = open.last()
                            && Some(top.entry) != entry.parent()
                        {
                            let closed = open.pop().expect("BUG: the loop saw a top");
                            scope = closed.before;
                        }
                        let skipping = open.last().is_some_and(|top| !top.entered);
                        match entry {
                            Entry::Effect { .. } => {
                                let before = scope.clone();
                                let entered = !skipping
                                    && match content.effect_layer(index) {
                                        Some(layer) => {
                                            let at = EntryAddress {
                                                node: id,
                                                entry: index,
                                            };
                                            match self.enter(layer, at, &scope) {
                                                Some(inner) => {
                                                    scope = inner;
                                                    true
                                                }
                                                None => false,
                                            }
                                        }
                                        None => false,
                                    };
                                open.push(Open {
                                    entry: index,
                                    before,
                                    entered,
                                });
                            }
                            Entry::Chunk { chunk, .. } if !skipping => self.chunk(chunk, &scope),
                            Entry::Slot { node: child, .. } if !skipping => {
                                let child = *child;
                                let at_slot = scope.clone();
                                stack.push(Visit::Entries {
                                    node: id,
                                    next: position,
                                    open,
                                    scope,
                                });
                                stack.push(Visit::Node(child, at_slot));
                                break;
                            }
                            Entry::Chunk { .. } | Entry::Slot { .. } => {}
                        }
                    }
                }
            }
        }
    }

    /// The scope inside the effect `layer` at `at`, opened over `scope`; `None` when nothing
    /// under it draws or it draws on a mesh, not in this space.
    fn enter(&mut self, layer: &Layer, at: EntryAddress, scope: &Scope) -> Option<Scope> {
        if self.device_scale == Some(at) {
            // The frame's scale to device pixels, left out (`painted_texts`).
            return Some(scope.clone());
        }
        let mut inner = scope.clone();
        if let Layer::Transform(transform) = layer {
            inner.transform *= transform.transform().flattened();
        } else {
            let offset = layer.local_translation();
            if !offset.is_zero() {
                inner.transform *= Matrix4::translation(offset.dx, offset.dy, 0.0);
            }
        }
        match layer {
            Layer::Offset(_)
            | Layer::Transform(_)
            | Layer::Leader(_)
            | Layer::AnnotatedRegion(_)
            | Layer::Crossing(_)
            | Layer::MeshMotion(_)
            | Layer::OverPopups(_) => {}
            Layer::ClipRect(clip) => {
                if clip.is_clipping() {
                    let region = Region::of_rect(&scope.transform, clip.clip_rect());
                    inner.clip = scope.clip.narrowed(&region, ClipOp::Intersect);
                }
            }
            Layer::ClipRRect(clip) => {
                if clip.is_clipping() {
                    let region = Region::of_rrect(&scope.transform, &clip.clip_rrect());
                    inner.clip = scope.clip.narrowed(&region, ClipOp::Intersect);
                }
            }
            Layer::ClipPath(clip) => {
                if clip.is_clipping() {
                    let region = Region::of_bounds(&scope.transform, clip.bounds());
                    inner.clip = scope.clip.narrowed(&region, ClipOp::Intersect);
                }
            }
            Layer::ClipSuperellipse(clip) => {
                if clip.is_clipping() {
                    let region = Region::of_bounds(&scope.transform, clip.bounds());
                    inner.clip = scope.clip.narrowed(&region, ClipOp::Intersect);
                }
            }
            Layer::Opacity(opacity) => {
                let composite = opacity.composite();
                if composite.reaches_past_its_content() {
                    // It changes what is painted wherever its clips allow, where the group is
                    // empty too. Under any other mode the marks inside tell where.
                    self.push(None, Mark::Other(ContrastUnknown::UnresolvedEffect), scope);
                }
                if !composite.draws_as_recorded() {
                    inner.effect = inner.effect.unresolved();
                }
            }
            Layer::ColorFilter(_) | Layer::ShaderMask(_) => {
                inner.effect = inner.effect.unresolved();
            }
            Layer::ImageFilter(_) | Layer::Picture(_) => inner.effect = Effect::Spread,
            Layer::PictureMotion(decorated) => {
                // It draws in place of its subtree, by the time.
                let region = Region::of_bounds(&scope.transform, decorated.reach());
                self.push(
                    Some(region.may),
                    Mark::Other(ContrastUnknown::UnresolvedEffect),
                    scope,
                );
                return None;
            }
            Layer::BackdropFilter(filter) => {
                // It filters what is already behind its bounds; what it holds paints as recorded.
                let region = Region::of_bounds(&scope.transform, filter.bounds());
                self.push(
                    Some(region.may),
                    Mark::Other(ContrastUnknown::UnresolvedEffect),
                    scope,
                );
            }
            // The subtree is drawn on a mesh of a scene, not in this space: what it paints has
            // no backdrop here to read (ADR-0438), and a popup's on another surface (ADR-0536 §5).
            Layer::Popup(_) if self.reads == Reads::Drawings => {
                // Its page stands where its corner is, with nothing else of what is around it.
                return Some(Scope {
                    transform: popup_placement(&inner.transform)?,
                    ..Scope::window()
                });
            }
            Layer::MeshSurface(_) | Layer::Popup(_) => return None,
            Layer::Follower(_) => {
                let transform = self.version.follower_transform(at)?;
                inner.transform = scope.transform * transform;
            }
        }
        Some(inner)
    }

    /// The commands of `chunk`, under `scope`.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per draw op, naming every op so a new one is decided here"
    )]
    fn chunk(&mut self, chunk: &Chunk, scope: &Scope) {
        self.owner = Some(chunk.owner());
        let mut current = scope.clone();
        // A save inside the list is closed by its restore; a list that leaves one open ends
        // with it, as the replay does.
        let mut saved: Vec<Scope> = Vec::new();
        for command in chunk.commands() {
            let transform = scope.transform * *command.transform;
            match command.op {
                DrawOp::Save => saved.push(current.clone()),
                DrawOp::SaveLayer { bounds, paint } => {
                    saved.push(current.clone());
                    // Nothing the layer holds shows outside its bounds (`Canvas::save_layer`).
                    let region = bounds.map(|bounds| Region::of_rect(&transform, bounds));
                    if paint.blend_mode != BlendMode::SrcOver {
                        // Another mode composites the layer's whole region at its restore,
                        // where nothing was drawn too, so it changes what is painted there.
                        self.push(
                            region.as_ref().map(|region| region.may),
                            Mark::Other(ContrastUnknown::UnresolvedEffect),
                            &current,
                        );
                    }
                    if let Some(region) = &region {
                        current.clip = current.clip.narrowed(region, ClipOp::Intersect);
                    }
                    if solid(paint).is_none_or(|color| !color.is_opaque()) {
                        current.effect = current.effect.unresolved();
                    }
                }
                DrawOp::Restore | DrawOp::RestoreLayer => {
                    if let Some(outer) = saved.pop() {
                        current = outer;
                    }
                }
                DrawOp::ClipRect { rect, clip_op, .. } => {
                    let region = Region::of_rect(&transform, *rect);
                    current.clip = current.clip.narrowed(&region, *clip_op);
                }
                DrawOp::ClipRRect { rrect, clip_op, .. } => {
                    let region = Region::of_rrect(&transform, command.payload(*rrect));
                    current.clip = current.clip.narrowed(&region, *clip_op);
                }
                DrawOp::ClipRSuperellipse {
                    rsuperellipse,
                    clip_op,
                    ..
                } => {
                    let region =
                        Region::of_bounds(&transform, command.payload(*rsuperellipse).outer_rect());
                    current.clip = current.clip.narrowed(&region, *clip_op);
                }
                DrawOp::ClipPath { path, clip_op, .. } => {
                    let region =
                        Region::of_bounds(&transform, command.payload(*path).compute_bounds());
                    current.clip = current.clip.narrowed(&region, *clip_op);
                }
                DrawOp::Paragraph {
                    paragraph,
                    offset,
                    fill,
                } => self.text(
                    chunk.owner(),
                    paragraph,
                    *offset,
                    fill,
                    &transform,
                    &current,
                ),
                DrawOp::ParagraphShadow {
                    paragraph,
                    offset,
                    sigma,
                    ..
                } => {
                    let glyphs = text_box(paragraph, *offset);
                    let spread = SHADOW_SPREAD_PER_SIGMA * f64::from(sigma.get());
                    self.paint_blurred(&transform, glyphs, spread, &current);
                }
                DrawOp::Rect { rect, paint } => {
                    self.fill(&transform, &RRect::from_rect(*rect), paint, &current);
                }
                DrawOp::RRect { rrect, paint } => {
                    self.fill(&transform, command.payload(*rrect), paint, &current);
                }
                DrawOp::RSuperellipse {
                    rsuperellipse,
                    paint,
                } => {
                    // An `n = 4` superellipse strictly encloses its inscribed `n = 2`
                    // `RRect`, and `Region::of_rrect` claims only the two corner-free
                    // interior bands as surely covered: under-claiming corner shoulder
                    // pixels stays conservative for text-contrast auditing without
                    // risking false positives near curved edges.
                    let rse = command.payload(*rsuperellipse);
                    let inscribed = RRect::from_rect_and_corners(
                        rse.outer_rect(),
                        rse.tl_radius(),
                        rse.tr_radius(),
                        rse.br_radius(),
                        rse.bl_radius(),
                    );
                    self.fill(&transform, &inscribed, paint, &current);
                }
                DrawOp::Color { color, blend_mode } => {
                    let solid = (*blend_mode == BlendMode::SrcOver).then_some(*color);
                    self.flood(solid, &current);
                }
                DrawOp::Paint { paint } => self.flood(solid(paint), &current),
                DrawOp::Circle {
                    center,
                    radius,
                    paint,
                } => {
                    let around = Rect::from_ltrb(
                        center.x - radius.abs(),
                        center.y - radius.abs(),
                        center.x + radius.abs(),
                        center.y + radius.abs(),
                    );
                    self.paint_shape(&transform, around, paint, &current);
                }
                DrawOp::Oval { rect, paint } | DrawOp::Arc { rect, paint, .. } => {
                    self.paint_shape(&transform, *rect, paint, &current);
                }
                DrawOp::Line { p1, p2, paint } => {
                    // A line is stroked whatever the style.
                    let width = paint.stroke_width.abs();
                    let line = Rect::from_points(*p1, *p2);
                    if draws_ink(paint) {
                        let ink = line.inflate(width / 2.0, width / 2.0);
                        self.drew(transform.transform_rect(&ink));
                    }
                    let reach = width + blur_reach(paint);
                    self.push(
                        Some(transform.transform_rect(&line.inflate(reach, reach))),
                        Mark::Other(ContrastUnknown::UnresolvedBackdrop),
                        &current,
                    );
                }
                DrawOp::Path { path, paint } => {
                    let bounds = command.payload(*path).compute_bounds();
                    self.paint_shape(&transform, bounds, paint, &current);
                }
                // The ring keeps what it draws and what it may touch in one, and only that asks for ink.
                DrawOp::DRRect { paint, .. }
                    if self.reads == Reads::Drawings && !draws_ink(paint) => {}
                DrawOp::DRRect { rrects, paint } => {
                    let rrects = command.payload(*rrects);
                    let reach = reach(paint);
                    self.paint_ring(
                        &transform,
                        rrects.outer.rect,
                        Some(rrects.inner),
                        reach,
                        &current,
                    );
                }
                DrawOp::Border { band } => {
                    let band = command.payload(*band);
                    if self.reads == Reads::Drawings
                        && band.colors.iter().all(Color::is_transparent)
                    {
                        continue;
                    }
                    self.paint_ring(&transform, band.outer.rect, band.hole(), 0.0, &current);
                }
                DrawOp::Shadow {
                    path, elevation, ..
                } => {
                    let outline = command.payload(*path).compute_bounds();
                    let spread = SHADOW_SPREAD_PER_ELEVATION * elevation.abs();
                    self.paint_blurred(&transform, outline, spread, &current);
                }
                DrawOp::BoxShadow {
                    silhouette,
                    side,
                    offset,
                    sigma,
                    ..
                } => {
                    let silhouette = command.payload(*silhouette).bounding_rect();
                    let (cast, spread) = match side {
                        BoxShadowSide::Outer => (
                            silhouette.translate_offset(*offset),
                            SHADOW_SPREAD_PER_SIGMA * f64::from(sigma.get()),
                        ),
                        BoxShadowSide::Inset { .. } => (silhouette, 0.0),
                    };
                    self.paint_blurred(&transform, cast, spread, &current);
                }
                DrawOp::Image { dst, .. }
                | DrawOp::NativeView { dst, .. }
                | DrawOp::ImageRepeat { dst, .. }
                | DrawOp::ImageFiltered { dst, .. }
                | DrawOp::Spatial { dst, .. } => {
                    self.paint_other(Some(transform.transform_rect(dst)), &current);
                }
                DrawOp::ImageNineSlice { placement, .. } => {
                    let dst = &command.payload(*placement).dst;
                    self.paint_other(Some(transform.transform_rect(dst)), &current);
                }
                DrawOp::Texture { placement, .. } => {
                    let dst = &command.payload(*placement).dst;
                    self.paint_other(Some(transform.transform_rect(dst)), &current);
                }
                DrawOp::Points { points, paint, .. } => {
                    let reach = paint.stroke_width.abs();
                    let local = points
                        .iter()
                        .map(|point| Rect::from_points(*point, *point))
                        .reduce(|all, point| all.union(&point))
                        .map(|all| all.inflate(reach, reach));
                    if let Some(local) = local {
                        self.paint_other(Some(transform.transform_rect(&local)), &current);
                    }
                }
                DrawOp::Vertices { mesh, .. } => {
                    let local = command
                        .payload(*mesh)
                        .vertices
                        .iter()
                        .map(|point| Rect::from_points(*point, *point))
                        .reduce(|all, point| all.union(&point));
                    if let Some(local) = local {
                        self.paint_other(Some(transform.transform_rect(&local)), &current);
                    }
                }
                DrawOp::LineMesh { lines, .. } => {
                    let DrawnLines { mesh, stroke, .. } = command.payload(*lines);
                    let local = mesh.bounds().expand(stroke.width.local_reach());
                    let shown = transform.transform_rect(&local);
                    self.paint_other(Some(shown.expand(stroke.width.physical_reach())), &current);
                }
                DrawOp::AreaMesh { areas, .. } => {
                    let local = command.payload(*areas).bounds();
                    self.paint_other(Some(transform.transform_rect(&local)), &current);
                }
                DrawOp::MeshGradient { rect, mesh, .. } => {
                    let unit = command.payload(*mesh).bounds();
                    let local = Rect::from_ltrb(
                        rect.left() + unit.left() * rect.width(),
                        rect.top() + unit.top() * rect.height(),
                        rect.left() + unit.right() * rect.width(),
                        rect.top() + unit.bottom() * rect.height(),
                    );
                    self.paint_other(Some(transform.transform_rect(&local)), &current);
                }
                DrawOp::ImageRegion { region, .. } => {
                    let dst = command.payload(*region).dst;
                    self.drew(transform.transform_rect(&dst));
                    self.push(
                        None,
                        Mark::Other(ContrastUnknown::UnresolvedBackdrop),
                        &current,
                    );
                }
                // Its sprites land where their own transforms put them: anywhere its clip leaves.
                DrawOp::Atlas { .. } => {
                    self.paint_other(None, &current);
                }
            }
        }
    }

    /// `shape` drawn with `paint`: a sharp fill surely covers it, and a stroke or a blur leaves no
    /// one colour as far as it reaches.
    fn fill(&mut self, transform: &Matrix4, shape: &RRect, paint: &Paint, current: &Scope) {
        if reach(paint) > 0.0 {
            self.paint_shape(transform, shape.rect, paint, current);
            return;
        }
        let color = solid(paint);
        if color.is_some_and(|color| color.is_transparent()) {
            return;
        }
        let region = Region::of_rrect(transform, shape);
        self.drew(region.may);
        let sure = current.clip.sure.within(&region.sure);
        let unresolved_shape = current.clip.unresolved_shape || !region.exact;
        self.push(
            Some(region.may),
            solid_mark(color, sure, unresolved_shape, current),
            current,
        );
    }

    /// A paint over everything its clip leaves, solid in `color` when it is one.
    fn flood(&mut self, color: Option<Color>, current: &Scope) {
        if color.is_some_and(|color| color.is_transparent()) {
            return;
        }
        if self.reads == Reads::Drawings
            && let Some(owner) = self.owner
        {
            self.drawn_by(owner).floods = true;
        }
        let mark = solid_mark(
            color,
            current.clip.sure.clone(),
            current.clip.unresolved_shape,
            current,
        );
        self.push(None, mark, current);
    }

    /// The shape in the box `local` drawn with `paint`, which leaves no one colour as far as it
    /// may reach.
    fn paint_shape(
        &mut self,
        transform: &Matrix4,
        local: Rect<f64>,
        paint: &Paint,
        current: &Scope,
    ) {
        if draws_ink(paint) {
            // A stroke stands half inside its shape.
            let half = match paint.style {
                PaintStyle::Stroke => paint.stroke_width.abs() / 2.0,
                PaintStyle::Fill => 0.0,
            };
            self.drew(transform.transform_rect(&local.inflate(half, half)));
        }
        let reach = reach(paint);
        self.push(
            Some(transform.transform_rect(&local.inflate(reach, reach))),
            Mark::Other(ContrastUnknown::UnresolvedBackdrop),
            current,
        );
    }

    /// A paint that does not resolve to one colour, touching `may` (`None`: anywhere).
    fn paint_other(&mut self, may: Option<Rect<f64>>, current: &Scope) {
        if let Some(may) = may {
            self.drew(may);
        }
        self.push(
            may,
            Mark::Other(ContrastUnknown::UnresolvedBackdrop),
            current,
        );
    }

    /// A ring between the box `outer` and `hole`, moved out by `reach` on either side of its edges:
    /// its four sides, and what the corners of the hole leave of the hole's box. `None` for a ring
    /// without a hole, and one whose hole is not inside `outer` is taken for the whole box.
    fn paint_ring(
        &mut self,
        transform: &Matrix4,
        outer: Rect<f64>,
        hole: Option<RRect>,
        reach: f64,
        current: &Scope,
    ) {
        let mut paint = |part: Rect<f64>| {
            let part = part.inflate(reach, reach);
            self.paint_other(Some(transform.transform_rect(&part)), current);
        };
        let Some(hole) = hole.filter(|hole| {
            let hole = hole.rect;
            hole.left() >= outer.left()
                && hole.top() >= outer.top()
                && hole.right() <= outer.right()
                && hole.bottom() <= outer.bottom()
                && hole.width() > 0.0
                && hole.height() > 0.0
        }) else {
            paint(outer);
            return;
        };
        let (x0, y0, x1, y1) = (outer.left(), outer.top(), outer.right(), outer.bottom());
        let (left, top) = (hole.rect.left(), hole.rect.top());
        let (right, bottom) = (hole.rect.right(), hole.rect.bottom());
        for side in [
            Rect::from_ltrb(x0, y0, left, y1),
            Rect::from_ltrb(right, y0, x1, y1),
            Rect::from_ltrb(x0, y0, x1, top),
            Rect::from_ltrb(x0, bottom, x1, y1),
        ] {
            if side.width() > 0.0 && side.height() > 0.0 {
                paint(side);
            }
        }
        for (radius, x, y) in [
            (hole.top_left, left, top),
            (hole.top_right, right - hole.top_right.x, top),
            (
                hole.bottom_right,
                right - hole.bottom_right.x,
                bottom - hole.bottom_right.y,
            ),
            (hole.bottom_left, left, bottom - hole.bottom_left.y),
        ] {
            if radius.x > 0.0 && radius.y > 0.0 {
                paint(Rect::from_xywh(x, y, radius.x, radius.y));
            }
        }
    }

    /// A shadow of `silhouette`, in the space `transform` maps from, whose blur reaches `spread`
    /// past it, both carried by the map (ADR-0545 §1).
    fn paint_blurred(
        &mut self,
        transform: &Matrix4,
        silhouette: Rect<f64>,
        spread: f64,
        current: &Scope,
    ) {
        let extent = DamageExtent::Bounded(silhouette.expand(spread));
        self.push(
            extent.transformed(transform).covering_rect(),
            Mark::Other(ContrastUnknown::UnresolvedBackdrop),
            current,
        );
    }

    /// Keeps a paint touching `may` (`None`: anywhere) under `current`: inside its clip, or
    /// anywhere its clip leaves under a spreading effect or when its extent is not finite. A
    /// paint nothing of which shows is not kept.
    fn push(&mut self, may: Option<Rect<f64>>, mark: Mark, current: &Scope) {
        if self.reads == Reads::Drawings {
            return;
        }
        let may = match may {
            Some(may) if may.is_finite() && current.effect != Effect::Spread => Some(may),
            _ => current.clip.may,
        };
        let may = match may {
            Some(may) => match current.clip.shown(may) {
                Some(shown) => Some(shown),
                None => return,
            },
            None => None,
        };
        self.paints.push(PaintReport { may, mark });
    }

    /// The halo of a word, whose lines take `bounds`, in `color`. A text whose box is in that of the
    /// halo is the word drawn over it, and what surrounds its letters is the halo.
    fn halo(
        &mut self,
        bounds: Rect<f64>,
        color: Option<Color>,
        transform: &Matrix4,
        current: &Scope,
    ) {
        let bounds = transform.transform_rect(&bounds);
        if color.is_some_and(|color| color.is_transparent()) {
            return;
        }
        if !bounds.is_finite() || !keeps_rects(transform) {
            self.push(
                None,
                Mark::Other(ContrastUnknown::UnresolvedEffect),
                current,
            );
            return;
        }
        let sure = current.clip.sure.within(&[bounds]);
        let mark = solid_mark(color, sure, current.clip.unresolved_shape, current);
        self.push(Some(bounds), mark, current);
    }

    /// A paragraph `painter` painted at `offset` with `fill`, under `transform` and `current`.
    fn text(
        &mut self,
        painter: RenderId,
        paragraph: &ShapedParagraph,
        offset: flui_foundation::geometry::Offset<f64>,
        fill: &GlyphFill,
        transform: &Matrix4,
        current: &Scope,
    ) {
        if paragraph.is_halo() {
            self.halo(
                text_box(paragraph, offset),
                fill.color(),
                transform,
                current,
            );
            return;
        }
        if self.reads == Reads::Drawings {
            let color = |run: ShapedRun<'_>| run.fill().unwrap_or(fill).color();
            let is_seen = |run| color(run).is_none_or(|color| !color.is_transparent());
            if paragraph.runs().any(is_seen) {
                self.wrote(paragraph, offset, transform);
            }
            return;
        }
        let bounds = transform.transform_rect(&text_box(paragraph, offset));
        if !bounds.is_finite() {
            self.paint_other(None, current);
            return;
        }
        let Some(shown) = current.clip.shown(bounds) else {
            return;
        };
        let scale = axis_scale(transform);
        let runs: Vec<RunFacts> = paragraph
            .runs()
            .filter(|run| !run.glyphs().is_empty())
            .map(|run| RunFacts {
                color: run.fill().unwrap_or(fill).color(),
                font_size: f64::from(run.font_size()) * scale,
            })
            // A transparent run paints nothing to read; a text with no other run is not judged.
            .filter(|run| run.color.is_none_or(|color| !color.is_transparent()))
            .collect();
        let judged = !runs.is_empty() && !paragraph.text().trim().is_empty();
        let backdrop = if !judged {
            None
        } else if current.effect != Effect::Resolved || !keeps_rects(transform) {
            Some(Err(ContrastUnknown::UnresolvedEffect))
        } else {
            Some(self.behind(&shown).map(|behind| Backdrop {
                behind,
                over: Vec::new(),
            }))
        };
        self.paints.push(PaintReport {
            may: Some(shown),
            mark: Mark::Other(ContrastUnknown::UnresolvedBackdrop),
        });
        if let Some(backdrop) = backdrop {
            self.texts.push(PaintedText {
                painter,
                text: paragraph.text().to_owned(),
                runs,
                bold: boldness(paragraph.span_weights()),
                backdrop,
                shown,
                after: self.paints.len(),
            });
        }
    }

    /// The opaque colour behind `rect`, from the paints so far: the last solid fill that covers
    /// it whole, with the translucent ones above it composited on.
    fn behind(&self, rect: &Rect<f64>) -> Result<Color, ContrastUnknown> {
        let mut over: Vec<Color> = Vec::new();
        for paint in self.paints.iter().rev() {
            if !paint.touches(rect) {
                continue;
            }
            match &paint.mark {
                Mark::Solid { color, sure, .. } if sure.holds(rect) => {
                    if color.is_opaque() {
                        return Ok(over
                            .iter()
                            .rev()
                            .fold(*color, |below, above| above.blend_over(below)));
                    }
                    over.push(*color);
                }
                Mark::Solid {
                    unresolved_shape: true,
                    ..
                } => return Err(ContrastUnknown::UnresolvedEffect),
                Mark::Solid { .. } => return Err(ContrastUnknown::UnresolvedBackdrop),
                Mark::Other(why) => return Err(*why),
            }
        }
        Err(ContrastUnknown::NothingOpaqueBehind)
    }
}

/// What a fill in `color` (`None`: not one solid colour) leaves under `current`, surely covering
/// `sure`.
fn solid_mark(color: Option<Color>, sure: Cover, unresolved_shape: bool, current: &Scope) -> Mark {
    match color {
        Some(color) if current.effect == Effect::Resolved => Mark::Solid {
            color,
            sure,
            unresolved_shape,
        },
        Some(_) => Mark::Other(ContrastUnknown::UnresolvedEffect),
        None => Mark::Other(ContrastUnknown::UnresolvedBackdrop),
    }
}

/// How far past the outline of its shape `paint` may draw, in the units the shape is given in: the
/// width of a stroke and the spread of a mask filter's blur.
fn reach(paint: &Paint) -> f64 {
    let stroke = match paint.style {
        PaintStyle::Stroke => paint.stroke_width.abs(),
        PaintStyle::Fill => 0.0,
    };
    stroke + blur_reach(paint)
}

/// How far past its ink the blur of a mask filter of `paint` spreads.
fn blur_reach(paint: &Paint) -> f64 {
    paint
        .mask_filter
        .map_or(0.0, |filter| SHADOW_SPREAD_PER_SIGMA * filter.sigma().abs())
}

/// Whether `paint` draws a shape a person sees the edges of: in a colour, and not as a blur.
fn draws_ink(paint: &Paint) -> bool {
    (paint.shader.is_some() || !paint.color.is_transparent()) && blur_reach(paint) == 0.0
}

/// The colour `paint` fills with when it is one solid colour composited source-over.
fn solid(paint: &Paint) -> Option<Color> {
    (paint.style == PaintStyle::Fill
        && paint.shader.is_none()
        && paint.blend_mode == BlendMode::SrcOver
        && paint.dash_pattern.is_none())
    .then_some(paint.color)
}

/// The box a paragraph at `offset` sets its glyphs in: its laid-out line boxes. Its ink bounds
/// are a damage extent, every pixel any glyph of its faces could reach, and run far past the
/// words, so a fill behind the text would never be seen to cover them.
fn text_box(
    paragraph: &ShapedParagraph,
    offset: flui_foundation::geometry::Offset<f64>,
) -> Rect<f64> {
    Rect::from_origin_size(Point::new(offset.dx, offset.dy), paragraph.size())
}

/// Whether `transform` maps every axis-aligned rectangle onto one: a scale and translation,
/// with or without a quarter turn or a flip, in the plane.
fn keeps_rects(transform: &Matrix4) -> bool {
    let m = &transform.m;
    let affine = m[3] == 0.0 && m[7] == 0.0 && m[15] == 1.0;
    affine && ((m[1] == 0.0 && m[4] == 0.0) || (m[0] == 0.0 && m[5] == 0.0))
}

/// How much `transform` scales a glyph: the smaller of its two axis scales, so a squashed text
/// counts at its smaller size.
fn axis_scale(transform: &Matrix4) -> f64 {
    let m = &transform.m;
    let x = m[0].hypot(m[1]);
    let y = m[4].hypot(m[5]);
    x.min(y)
}

/// The overlap of `a` and `b`, empty when they do not overlap.
fn overlap(a: &Rect<f64>, b: &Rect<f64>) -> Rect<f64> {
    a.intersect(b)
        .unwrap_or_else(|| Rect::from_ltrb(0.0, 0.0, 0.0, 0.0))
}

/// The rectangles of `a` ∩ `b`, two unions: each pair's overlap, the largest kept.
fn intersect_unions(a: &[Rect<f64>], b: &[Rect<f64>]) -> SmallVec<[Rect<f64>; 4]> {
    let mut out: SmallVec<[Rect<f64>; 4]> = a
        .iter()
        .flat_map(|a| b.iter().map(move |b| overlap(a, b)))
        .filter(|rect| !rect.is_empty())
        .collect();
    if out.len() > MAX_SURE_RECTS {
        out.sort_short_by(|a, b| b.area().total_cmp(&a.area()));
        out.truncate(MAX_SURE_RECTS);
    }
    out
}

/// Whether a shaped paragraph's spans are bold, from the weights they were shaped with.
fn boldness(weights: impl Iterator<Item = f32>) -> Boldness {
    let (mut bold, mut regular) = (false, false);
    for weight in weights {
        if weight >= 700.0 {
            bold = true;
        } else {
            regular = true;
        }
    }
    match (bold, regular) {
        (true, false) => Boldness::Bold,
        (true, true) => Boldness::Mixed,
        (false, _) => Boldness::Regular,
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Matrix4, RRect, Radius, Rect};
    use smallvec::SmallVec;

    use super::{Region, axis_scale, intersect_unions, keeps_rects};

    /// What a rounded rectangle surely covers is the two bands clear of its corners: the one
    /// between the larger left and larger right radius, the one between the larger top and larger
    /// bottom radius, each placed by the transform, and a band with no area is left out.
    #[test]
    fn a_rounded_rect_surely_covers_the_bands_clear_of_its_widest_corners() {
        let place = Matrix4::translation(100.0, 200.0, 0.0);
        let at = |rect: Rect<f64>| {
            Rect::from_ltrb(
                rect.left() + 100.0,
                rect.top() + 200.0,
                rect.right() + 100.0,
                rect.bottom() + 200.0,
            )
        };
        let rrect = RRect::new(
            Rect::from_ltrb(10.0, 20.0, 110.0, 80.0),
            Radius::new(5.0, 7.0),
            Radius::new(11.0, 3.0),
            Radius::new(2.0, 13.0),
            Radius::new(9.0, 4.0),
        );
        let region = Region::of_rrect(&place, &rrect);
        assert!(region.exact);
        assert_eq!(region.may, at(rrect.rect));
        assert_eq!(
            region.sure.to_vec(),
            [
                at(Rect::from_ltrb(19.0, 20.0, 99.0, 80.0)),
                at(Rect::from_ltrb(10.0, 27.0, 110.0, 67.0)),
            ],
        );

        // Radii wider than the rectangle are fitted to it, which leaves no band between left and right.
        let narrow = RRect::from_rect_and_corners(
            Rect::from_ltrb(0.0, 0.0, 10.0, 100.0),
            Radius::new(8.0, 5.0),
            Radius::new(8.0, 5.0),
            Radius::new(8.0, 5.0),
            Radius::new(8.0, 5.0),
        );
        let region = Region::of_rrect(&Matrix4::IDENTITY, &narrow);
        assert_eq!(
            region.sure.to_vec(),
            [Rect::from_ltrb(0.0, 3.125, 10.0, 96.875)]
        );

        // Radii taller than the rectangle are fitted to it, which leaves no band between top and bottom.
        let short = RRect::from_rect_and_corners(
            Rect::from_ltrb(0.0, 0.0, 100.0, 10.0),
            Radius::new(5.0, 8.0),
            Radius::new(5.0, 8.0),
            Radius::new(5.0, 8.0),
            Radius::new(5.0, 8.0),
        );
        let region = Region::of_rrect(&Matrix4::IDENTITY, &short);
        assert_eq!(
            region.sure.to_vec(),
            [Rect::from_ltrb(3.125, 0.0, 96.875, 10.0)]
        );

        // A corner without a radius on both axes is square, whatever it states on one.
        let square = RRect::from_rect_and_corners(
            Rect::from_ltrb(0.0, 0.0, 100.0, 40.0),
            Radius::new(200.0, 0.0),
            Radius::new(0.0, 200.0),
            Radius::ZERO,
            Radius::ZERO,
        );
        let region = Region::of_rrect(&Matrix4::IDENTITY, &square);
        assert_eq!(region.sure.to_vec(), [square.rect; 2]);

        // A transform that does not keep rectangles leaves nothing surely covered.
        let region = Region::of_rrect(&Matrix4::rotation_z(0.3), &rrect);
        assert!(!region.exact);
        assert!(region.sure.is_empty());
    }

    /// A rectangle under a rotation is known by its bounding box alone.
    #[test]
    fn a_rect_under_a_transform_that_keeps_rects_is_exact() {
        let rect = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
        let scaled = Region::of_rect(&Matrix4::scaling(2.0, 3.0, 1.0), rect);
        assert!(scaled.exact);
        assert_eq!(
            scaled.sure.to_vec(),
            [Rect::from_ltrb(0.0, 0.0, 20.0, 30.0)]
        );
        let turned = Region::of_rect(&Matrix4::rotation_z(0.3), rect);
        assert!(!turned.exact);
        assert!(turned.sure.is_empty());
    }

    fn with(entries: &[(usize, f64)]) -> Matrix4 {
        let mut matrix = Matrix4::IDENTITY;
        for &(index, value) in entries {
            matrix.m[index] = value;
        }
        matrix
    }

    /// The transforms that map every rectangle onto one: a scale and a translation, with a flip
    /// or a quarter turn, and nothing that skews, rotates by another angle or projects.
    #[test]
    fn a_transform_keeps_rects_only_as_a_scale_translation_flip_or_quarter_turn() {
        for (name, matrix, keeps) in [
            ("identity", Matrix4::IDENTITY, true),
            ("a scale", Matrix4::scaling(2.0, 3.0, 1.0), true),
            ("a translation", Matrix4::translation(5.0, 6.0, 0.0), true),
            ("a flip", Matrix4::scaling(-1.0, 1.0, 1.0), true),
            (
                "a quarter turn",
                with(&[(0, 0.0), (1, 1.0), (4, -1.0), (5, 0.0)]),
                true,
            ),
            (
                "a quarter turn the other way",
                with(&[(0, 0.0), (1, -1.0), (4, 1.0), (5, 0.0)]),
                true,
            ),
            ("a rotation by 0.3", Matrix4::rotation_z(0.3), false),
            ("a skew along x", with(&[(4, 0.5)]), false),
            ("a skew along y", with(&[(1, 0.5)]), false),
            ("a projection in x", with(&[(3, 0.1)]), false),
            ("a projection in y", with(&[(7, 0.1)]), false),
            ("a homogeneous scale", with(&[(15, 2.0)]), false),
            (
                "a matrix with a zero m0 and a non-zero m5",
                with(&[(0, 0.0), (1, 1.0), (4, 1.0), (5, 2.0)]),
                false,
            ),
        ] {
            assert_eq!(keeps_rects(&matrix), keeps, "{name}");
        }
    }

    /// A text counts at the smaller of its two axis scales, whichever axis that is, under a
    /// rotation as under none.
    #[test]
    fn a_text_counts_at_the_smaller_of_its_axis_scales_under_a_rotation() {
        let (sin, cos) = 0.3_f64.sin_cos();
        let scaled_then_turned =
            |x: f64, y: f64| with(&[(0, x * cos), (1, x * sin), (4, -y * sin), (5, y * cos)]);
        for (name, matrix, scale) in [
            ("x the smaller", scaled_then_turned(2.0, 3.0), 2.0),
            ("y the smaller", scaled_then_turned(3.0, 2.0), 2.0),
            ("no scale", Matrix4::IDENTITY, 1.0),
        ] {
            assert!((axis_scale(&matrix) - scale).abs() < 1e-12, "{name}");
        }
    }

    /// The rectangles of `a` ∩ `b` are each pair's overlap without the empty ones, and past eight
    /// the eight largest, largest first.
    #[test]
    fn the_overlaps_of_two_unions_keep_the_eight_largest() {
        // Three horizontal bands of heights 1, 3 and 7 crossed with four vertical bands of
        // widths 2, 5, 11 and 13: twelve overlaps whose areas are all different.
        let across: Vec<Rect<f64>> = [(0.0, 1.0), (20.0, 3.0), (40.0, 7.0)]
            .iter()
            .map(|&(top, height)| Rect::from_ltrb(0.0, top, 100.0, top + height))
            .collect();
        let down: Vec<Rect<f64>> = [(0.0, 2.0), (20.0, 5.0), (40.0, 11.0), (60.0, 13.0)]
            .iter()
            .map(|&(left, width)| Rect::from_ltrb(left, 0.0, left + width, 100.0))
            .collect();
        let kept = intersect_unions(&across, &down);
        let areas: Vec<f64> = kept.iter().map(Rect::area).collect();
        assert_eq!(
            areas,
            [91.0, 77.0, 39.0, 35.0, 33.0, 15.0, 14.0, 13.0],
            "{kept:?}"
        );

        // Exactly eight overlaps are all kept, in the order the pairs come.
        let exactly: SmallVec<[Rect<f64>; 4]> = intersect_unions(&across[..2], &down);
        let areas: Vec<f64> = exactly.iter().map(Rect::area).collect();
        assert_eq!(areas, [2.0, 5.0, 11.0, 13.0, 6.0, 15.0, 33.0, 39.0]);

        // An empty overlap is left out.
        let apart = [
            Rect::from_ltrb(0.0, 0.0, 10.0, 10.0),
            Rect::from_ltrb(50.0, 50.0, 60.0, 60.0),
        ];
        let one = [Rect::from_ltrb(5.0, 5.0, 20.0, 20.0)];
        assert_eq!(
            intersect_unions(&apart, &one).to_vec(),
            [Rect::from_ltrb(5.0, 5.0, 10.0, 10.0)]
        );
    }
}
