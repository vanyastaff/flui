//! Where a version's content lands: the chain of spaces from the surface
//! down to an entry, the footprint of an entry's scope and of a subtree, and
//! the transform a follower resolves to (ADR-0304 §3, §4).
//!
//! Scene space is the surface's device pixels. Footprints only over-report:
//! a filter spreads by its reach under the transform relative to the
//! boundary that holds it, and by its renderer kernel in device pixels, which
//! a scope and a subtree carry beside their local bounds (`Scope`) and
//! add once mapped to the surface, where no ancestor scales it.

use std::cell::Cell;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_painting::DamageExtent;
use flui_painting::paint::ImageFilter;
use smallvec::SmallVec;

use super::content::{BoundaryContent, Bounds, Entry, EntryIndex, LinkRole};
use super::id::NodeKey;
use super::owner::Placement;
use super::version::{Address, LeaderPlacement, NodeRecord, VersionInner};
use crate::damage::closure::{device_spread, footprint, magnification, moved};
use crate::layer::{Layer, Motion, TransformLayer};
use crate::link::{MAX_FOLLOWER_NESTING, invert};
use crate::{LayerLink, LeaderClip};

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
    fn carried(&self) -> f64 {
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
enum Map {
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

    pub(crate) fn push(&mut self, link: Link<'v>) {
        self.steps.push(link);
    }

    /// Appends a follower's resolved map.
    fn push_resolved(&mut self, map: Matrix4) {
        self.steps.push(Link::Resolved(self.resolved.len()));
        self.resolved.push(map);
    }

    /// The map `link`, a step of this chain, applies; `None` for a step that
    /// maps nothing.
    fn map(&self, link: &Link<'v>) -> Option<Map> {
        match *link {
            Link::Translate(offset) => Some(Map::Translate(offset)),
            Link::Matrix(layer) => Some(Map::of(layer)),
            Link::Resolved(index) => Some(Map::Matrix(self.resolved[index])),
            Link::Clip(_)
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
    fn of(layer: &TransformLayer) -> Self {
        Self::Matrix(layer.transform().flattened())
    }

    /// `rect` mapped by this map, covered by a rect.
    fn rect(self, rect: Rect<f64>) -> Reach {
        match self {
            Self::Translate(offset) => translated(rect, offset),
            Self::Matrix(matrix) => mapped(&matrix, rect),
        }
    }

    /// `ctm` followed, inward, by this map: `ctm · map`.
    fn after(self, ctm: &mut Matrix4) {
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

/// `rect` moved by `offset`.
fn translated(rect: Rect<f64>, offset: Offset) -> Reach {
    if !offset.is_finite() {
        return Reach::NonFinite;
    }
    Reach::rect(Rect::from_ltrb(
        rect.min.x + offset.dx,
        rect.min.y + offset.dy,
        rect.max.x + offset.dx,
        rect.max.y + offset.dy,
    ))
}

/// What a scope draws, in the space that holds it, and how far that reaches past
/// it on the surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Scope {
    /// Everything drawn, a blur's reach in it as a map that scales both axes alike
    /// takes it.
    pub(crate) local: Reach,
    /// How far the blurs of its shadows and masks reach, in units of the space. The
    /// renderer blurs as wide on both axes of the surface as the chain stretches the
    /// longer one, so where a map scales the axes apart `local` is short along the other
    /// by what this and the map say ([`blurred`]).
    pub(crate) spread: f64,
    /// How far its filters spread it, in device pixels, once it is mapped to the
    /// surface.
    pub(crate) kernel: f64,
}

impl Scope {
    pub(crate) const EMPTY: Self = Self {
        local: Reach::Nothing,
        spread: 0.0,
        kernel: 0.0,
    };

    /// What can land anywhere the clips around it allow.
    pub(crate) const ANYWHERE: Self = Self {
        local: Reach::Unbounded,
        ..Self::EMPTY
    };

    /// What is drawn there alone, with no blur in it and spread by no filter.
    pub(crate) fn drawn(local: Reach) -> Self {
        Self {
            local,
            ..Self::EMPTY
        }
    }

    /// What `layer` makes of a scope inside it, in the space that holds the
    /// layer, whatever maps that space ([`ToSurface::STORED`]). `None` for a
    /// follower, whose map is its version's to resolve.
    pub(crate) fn out_of(self, layer: &Layer) -> Option<Self> {
        if matches!(layer, Layer::Follower(_)) {
            return None;
        }
        let mut links = Links::new();
        layer_links(layer, None, None, &mut links);
        Some(self.through(&links, ToSurface::STORED))
    }

    /// Both scopes, side by side: the union of what they draw, the larger
    /// blur and the larger kernel.
    pub(crate) fn join(self, other: Self) -> Self {
        Self {
            local: self.local.union(other.local),
            spread: self.spread.max(other.spread),
            kernel: self.kernel.max(other.kernel),
        }
    }

    /// Whether `self`, the join of `before` and of scopes not read here, becomes the join of
    /// those and `after` by joining `after` alone ([`Reach::can_replace`]): how far a blur
    /// reaches is held as each side is, by another scope or by `after`.
    pub(crate) fn can_replace(self, before: Self, after: Self) -> bool {
        self.local.can_replace(before.local, after.local)
            && (before.spread < self.spread || after.spread >= before.spread)
    }

    /// What the boundary `child` draws in the space that slots it, from its
    /// stored bounds.
    fn slotted(child: &NodeRecord) -> Self {
        let own = child.scope();
        Self {
            local: match own.local {
                Reach::Rect(rect) => translated(rect, child.placement().offset()),
                other => other,
            },
            ..own
        }
    }

    /// The scope as the space `links` (outermost first) lead out to holds
    /// it, one step at a time from the innermost ([`Self::crossing`]).
    pub(crate) fn through(self, links: &Links<'_>, outer: ToSurface) -> Self {
        // The map from outside each step to the surface, over the ones between
        // it and the space `links` lead out to.
        let mut outside: SmallVec<[ToSurface; 16]> = SmallVec::with_capacity(links.steps.len());
        let mut to = outer;
        for link in &links.steps {
            outside.push(to);
            to = to.inside(links.map(link));
        }
        links
            .steps
            .iter()
            .zip(outside)
            .rev()
            .fold(self, |scope, (link, to)| scope.crossing(link, links, to))
    }

    /// The scope as [`Self::through`] answers it, where each of its four
    /// sides crosses every step of `links` on its own: a move, a scale, an
    /// exact quarter turn (`keeps_sides`), a cut and an extent each take a side
    /// to a side whatever the other three are, and keep the outermost of
    /// several the outermost.
    /// So the outermost of what siblings draw there is what the union of
    /// them draws, read a sibling at a time.
    ///
    /// `None` where a step mixes them: another turn in the plane or a
    /// perspective, a filter, and a clip that shows nothing of a scope, whose
    /// siblings' union may still stretch across the clip and take the scope's
    /// kernel there. A blur off the clip is not one, since it keeps the clip whole.
    /// So do two steps where `beside`, the widest blur of the siblings, is any: a
    /// scale of the axes apart, which grows their union by that blur, and a clip
    /// that cuts a scope with no blur of its own, which it keeps whole for a blurred
    /// union.
    pub(crate) fn through_by_side(self, links: &Links<'_>, beside: f64) -> Option<Self> {
        links.steps.iter().rev().try_fold(self, |scope, link| {
            let by_side = match *link {
                Link::Translate(_) | Link::Extent(_) | Link::Everywhere | Link::Hidden => true,
                Link::Matrix(..) | Link::Resolved(_) => match links.map(link) {
                    Some(Map::Matrix(matrix)) => {
                        scales_alike(&matrix) || (beside == 0.0 && keeps_sides(&matrix))
                    }
                    Some(Map::Translate(_)) | None => true,
                },
                Link::Clip(clip) => {
                    let shown = clipped(scope.local, Reach::rect(clip));
                    let whole = shown == scope.local;
                    let blurs = scope.spread > 0.0 && scope.local != Reach::Nothing;
                    blurs || (shown != Reach::Nothing && (whole || beside == 0.0))
                }
                Link::Filter(..) => false,
            };
            // No clip here cuts a scope away whole, and no map turns it, so nothing
            // kept of one reads the map to the surface.
            by_side.then(|| scope.crossing(link, links, ToSurface::STORED))
        })
    }

    /// The scope one step further out, across `link` of `links`. A filter
    /// moves what it takes and adds its spread to the kernel
    /// (`device_spread`), and a moving translation adds the pixel it carries
    /// (ADR-0425 §3); a clip over a scope with a kernel bounds it by the
    /// clip, its kernel spent, since a local bound cannot hold device pixels
    /// but the clip still bounds all they draw. A clip keeps what a pixel of the
    /// surface shows of the scope in it (`cut_by`), a pixel its anti-aliased edge
    /// shares with the scope included, by `to`, the map from outside the step to
    /// the surface. In a bound that is stored a blur crosses it on, since whether
    /// siblings hold one is read from their union, whatever clips stand above them ([`Self::through_by_side`]); under a chain
    /// that is known the cut spends it. A map
    /// that turns what it takes grows it first by what a pixel reaches there: a cut
    /// inside it kept what two boxes share, which a turned pixel that touches both can
    /// stand beside ([`ToSurface::reached`]).
    #[inline]
    fn crossing<'v>(self, link: &Link<'v>, links: &Links<'v>, to: ToSurface) -> Self {
        match *link {
            Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) => {
                let map = links.map(link);
                let local = match (self.local, map) {
                    (Reach::Rect(rect), Some(Map::Matrix(matrix))) => {
                        let rect = if keeps_sides(&matrix) {
                            rect
                        } else {
                            to.inside(map).reached(rect)
                        };
                        blurred(&matrix, rect, self.spread)
                    }
                    (Reach::Rect(rect), Some(map @ Map::Translate(_))) => map.rect(rect),
                    (other, _) => other,
                };
                // Whatever the scope draws: what siblings draw is mapped then as their union is.
                let spread = match map {
                    Some(Map::Matrix(matrix)) => widened(&matrix, self.spread).unwrap_or(0.0),
                    Some(Map::Translate(_)) | None => self.spread,
                };
                Self {
                    local,
                    spread,
                    kernel: self.kernel + link.carried(),
                }
            }
            Link::Hidden => Self::EMPTY,
            Link::Clip(clip) if self.kernel > 0.0 && self.local != Reach::Nothing => Self {
                local: Reach::rect(clip),
                kernel: 0.0,
                spread: if to.whole { 0.0 } else { self.spread },
            },
            Link::Clip(clip) => cut_by(clip, self, to),
            Link::Filter(filter, _) => {
                let spread = self.spread * magnification(filter);
                // Magnifiers past what `f64` holds say no reach for the blurs they take.
                let (local, spread) = if spread.is_finite() {
                    let kernel = Spread::Kernel;
                    (
                        filtered(filter, self.local, &Matrix4::IDENTITY, kernel),
                        spread,
                    )
                } else {
                    (Reach::Unbounded, 0.0)
                };
                Self {
                    local,
                    spread,
                    kernel: device_spread(filter, self.kernel),
                }
            }
            Link::Extent(rect) => Self {
                local: self.local.union(Reach::rect(rect)),
                ..self
            },
            Link::Everywhere => Self {
                local: Reach::Unbounded,
                ..self
            },
        }
    }
}

/// What of `clip` a pixel shows with some of `content` in it, both in one
/// space, whose map to the surface is `to` ([`Scope::crossing`]).
///
/// The maps above a bound that is stored are not known. A pixel under any that keep
/// the sides of a rect upright touches what the two share, or the edge of the clip
/// between them, whatever its size ([`Rect::shown_through`]). Where a turn stands
/// between the clip and them the clip is kept whole, and so it is where it cuts a
/// blur: how far that reaches is told on the surface, and neither what the clip and
/// the box share nor a strip of the clip says what a map that turns and scales the
/// axes apart brings of it into the clip.
///
/// Under a chain that is known the box is grown to all the blur reaches before it is
/// cut ([`ToSurface::blur`]), and the blur is spent there, as a kernel is at a clip:
/// no map further out adds what the clip took away. A turned pixel can touch the
/// clip and the box each beside a corner of what they share, so what is kept reaches a
/// pixel past that, or past the content, and content a pixel cannot span to is cut
/// away. A chain that bounds no distance keeps the clip whole.
fn cut_by(clip: Rect<f64>, content: Scope, to: ToSurface) -> Scope {
    let clip = Reach::rect(clip);
    let spent = |local| Scope {
        local,
        spread: 0.0,
        ..content
    };
    let (ink, open) = match (content.local, clip) {
        (Reach::Rect(ink), Reach::Rect(open)) => (ink, open),
        (Reach::Unbounded, Reach::Rect(_)) if to.whole => return spent(clip),
        (local, clip) => {
            return Scope {
                local: clipped(local, clip),
                ..content
            };
        }
    };
    let upright = to.keeps_sides();
    if !to.whole {
        let local = if clipped(content.local, clip) == content.local {
            content.local
        } else if upright && content.spread == 0.0 {
            Reach::rect(ink.shown_through(&open))
        } else {
            clip
        };
        return Scope { local, ..content };
    }
    let Some(blur) = to.blur(content.spread) else {
        return spent(clip);
    };
    let ink = outset(ink, blur);
    let within = match clipped(Reach::Rect(ink), clip) {
        Reach::Rect(shared) if shared == ink => return content,
        Reach::Rect(shared) if upright => return spent(Reach::Rect(shared)),
        Reach::Rect(shared) => shared,
        _ => ink,
    };
    let Some(pixel) = to.pixel() else {
        return spent(clip);
    };
    let kept = outset(within, pixel).intersect(&open);
    spent(kept.map_or(Reach::Nothing, Reach::rect))
}

/// `rect` grown by `x` and `y` on both sides of each axis.
fn outset(rect: Rect<f64>, (x, y): (f64, f64)) -> Rect<f64> {
    Rect::from_ltrb(
        rect.min.x - x,
        rect.min.y - y,
        rect.max.x + x,
        rect.max.y + y,
    )
}

/// How far, against the length beside it, a map may lean an upright side or scale one
/// axis past the other and pass for one that does not: no pixel shows it.
const LEAN: f64 = 1e-9;

/// The linear part of the map from a space to the surface, `[xx, xy, yx, yy]`
/// by column, as far as its reader knows the chain between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ToSurface {
    /// `None` under a perspective, which bounds no distance.
    plane: Option<[f64; 4]>,
    /// Whether it leads to the surface. A bound a version stores is taken without
    /// the maps above its space, which only its reader knows: what it keeps holds
    /// whatever upright scale they are, and the reader adds what a turn of theirs
    /// needs ([`Self::reached`]).
    whole: bool,
}

impl ToSurface {
    /// The surface's own.
    const SURFACE: Self = Self {
        plane: Some([1.0, 0.0, 0.0, 1.0]),
        whole: true,
    };

    /// The space of a bound that is stored.
    const STORED: Self = Self {
        whole: false,
        ..Self::SURFACE
    };

    /// From the space `matrix` maps.
    pub(crate) fn of(matrix: &Matrix4) -> Self {
        Self::SURFACE.inside(Some(Map::Matrix(*matrix)))
    }

    /// From the space `links` lead into.
    fn through(links: &Links<'_>) -> Self {
        links
            .steps
            .iter()
            .fold(Self::SURFACE, |to, link| to.inside(links.map(link)))
    }

    /// From the space inside `map`, a step of the space this one maps.
    fn inside(self, map: Option<Map>) -> Self {
        let Some(Map::Matrix(matrix)) = map else {
            return self;
        };
        let plane = self.plane.zip(plane_part(&matrix));
        Self {
            plane: plane.map(|([a, b, c, d], [xx, xy, yx, yy])| {
                [
                    a * xx + c * xy,
                    b * xx + d * xy,
                    a * yx + c * yy,
                    b * yx + d * yy,
                ]
            }),
            ..self
        }
    }

    /// How far past `spread` a blur that reaches it in the space does along x and along
    /// y there: the renderer blurs as wide on both axes of the surface as the map stretches
    /// the longer one ([`Scope::spread`]). `None` where the map collapses a direction or
    /// bounds no distance.
    fn blur(self, spread: f64) -> Option<(f64, f64)> {
        if spread == 0.0 {
            return Some((0.0, 0.0));
        }
        let widest = widened(&self.matrix()?, spread)?;
        let [xx, xy, yx, yy] = self.plane?;
        // The inverse takes a circle of the surface to an ellipse, as far along each axis as
        // the length of its row for the axis.
        let area = (xx * yy - xy * yx).abs();
        let past = |row: f64| (widest * row / area - spread).max(0.0);
        let (along_x, along_y) = (past(yx.hypot(yy)), past(xx.hypot(xy)));
        (along_x.is_finite() && along_y.is_finite()).then_some((along_x, along_y))
    }

    /// The map with no translation; `None` under a perspective.
    fn matrix(self) -> Option<Matrix4> {
        let [xx, xy, yx, yy] = self.plane?;
        let mut to = Matrix4::IDENTITY;
        (to.m[0], to.m[1], to.m[4], to.m[5]) = (xx, xy, yx, yy);
        Some(to)
    }

    /// How far apart along x and along y two points of one device pixel can lie
    /// in the space; `None` where the map collapses a direction or bounds no
    /// distance.
    fn pixel(self) -> Option<(f64, f64)> {
        self.matrix()?.pixel_reach()
    }

    /// What of the space the pixels that show the cut `rect` can stand in. A display list
    /// and a clip keep the box that ink and clip share, or a strip between the two. A pixel
    /// shows ink through a clip where it touches both, and an upright one then touches
    /// what was kept, since it meets it on each axis. A turned one meets it on each axis with
    /// the box around itself alone, and so holds a point within its reach of it.
    pub(crate) fn reached(self, rect: Rect<f64>) -> Rect<f64> {
        if self.keeps_sides() {
            return rect;
        }
        // A map that leaves the plane no area shows nothing, and one that bounds no distance
        // bounds nothing it maps either (`mapped`).
        self.pixel().map_or(rect, |reach| outset(rect, reach))
    }

    /// Whether an upright rect in the space is one on the surface, to a lean no pixel shows:
    /// [`Matrix4::rotation_z`] of a quarter turn keeps a rounding of its cosine.
    fn keeps_sides(self) -> bool {
        let leans_not = |across: f64, along: f64| across.abs() <= LEAN * along.abs();
        self.plane.is_some_and(|[a, b, c, d]| {
            (leans_not(b, a) && leans_not(c, d)) || (leans_not(a, b) && leans_not(d, c))
        })
    }
}

/// The 2×2 linear part of `matrix`, a map of a chain ([`Links::map`], so with
/// no depth in it), `[xx, xy, yx, yy]` by column; `None` under a perspective,
/// where a length grows by no one factor.
fn plane_part(matrix: &Matrix4) -> Option<[f64; 4]> {
    let m = &matrix.m;
    // Column-major: the linear part is entries 0, 1, 4 and 5, and the w row's
    // entries for x, y and the constant are 3, 7 and 15.
    (m[3] == 0.0 && m[7] == 0.0 && m[15] == 1.0).then(|| [m[0], m[1], m[4], m[5]])
}

/// Whether `matrix` takes each side of an upright rect to a side of an
/// upright rect, whatever the other three are: a move, a scale, a mirror and a
/// quarter turn whose cosine is 0 do. `Matrix4::rotation_z` of a quarter turn
/// keeps a rounding of the cosine (6e-17), which mixes the sides by that much,
/// and a bound taken by side would differ from the folded one in its last bits.
fn keeps_sides(matrix: &Matrix4) -> bool {
    plane_part(matrix).is_some_and(upright)
}

/// Whether `matrix` keeps the sides of a rect upright and scales both axes by one
/// factor, to a difference no pixel shows.
fn scales_alike(matrix: &Matrix4) -> bool {
    plane_part(matrix).is_some_and(|plane @ [xx, xy, yx, yy]| {
        let (x, y) = (xx.abs() + xy.abs(), yx.abs() + yy.abs());
        upright(plane) && (x - y).abs() <= LEAN * x.max(y)
    })
}

/// Whether a linear part takes each axis to an axis.
fn upright([a, b, c, d]: [f64; 4]) -> bool {
    (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0)
}

/// Where something lands, in one space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Reach {
    /// Nowhere.
    Nothing,
    /// Inside the rect.
    Rect(Rect<f64>),
    /// Anywhere.
    Unbounded,
    /// Somewhere a chain or a bound that is not finite cannot say.
    NonFinite,
}

impl Reach {
    pub(crate) fn of(bounds: Bounds) -> Self {
        match bounds {
            Bounds::Finite(rect) => Self::rect(rect),
            Bounds::Unbounded => Self::Unbounded,
        }
    }

    fn rect(rect: Rect<f64>) -> Self {
        if !rect.is_finite() {
            Self::NonFinite
        } else if rect.width() > 0.0 && rect.height() > 0.0 {
            Self::Rect(rect)
        } else {
            Self::Nothing
        }
    }

    pub(crate) fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::NonFinite, _) | (_, Self::NonFinite) => Self::NonFinite,
            (Self::Unbounded, _) | (_, Self::Unbounded) => Self::Unbounded,
            (Self::Nothing, reach) | (reach, Self::Nothing) => reach,
            (Self::Rect(a), Self::Rect(b)) => Self::Rect(a.union(&b)),
        }
    }

    /// Whether `self`, the union of `before` and of parts not read here,
    /// becomes the union of those parts and `after` by joining `after` alone:
    /// on each side `before` lies short of `self`, which another part then
    /// holds, or `after` reaches as far as it did. `false` where one of the
    /// three has no sides to compare.
    pub(crate) fn can_replace(self, before: Self, after: Self) -> bool {
        let (Some(whole), Some(before), Some(after)) =
            (self.sides(), before.sides(), after.sides())
        else {
            return false;
        };
        whole
            .iter()
            .zip(before)
            .zip(after)
            .all(|((whole, before), after)| before < *whole || after >= before)
    }

    /// How far it reaches left, up, right and down, which a union takes the
    /// greatest of; `None` for one no chain could place.
    fn sides(self) -> Option<[f64; 4]> {
        match self {
            Self::Nothing => Some([f64::NEG_INFINITY; 4]),
            Self::Rect(rect) => Some([-rect.min.x, -rect.min.y, rect.max.x, rect.max.y]),
            Self::Unbounded => Some([f64::INFINITY; 4]),
            Self::NonFinite => None,
        }
    }

    /// `self` grown by `kernel` device pixels, a reach already mapped to
    /// the surface: an infinite kernel has no bound.
    pub(crate) fn spread(self, kernel: f64) -> Self {
        match self {
            Self::Rect(_) if kernel == 0.0 => self,
            Self::Rect(_) if !kernel.is_finite() => Self::Unbounded,
            Self::Rect(rect) => Self::rect(rect.expand(kernel)),
            other => other,
        }
    }

    /// As stored bounds: an empty reach is an empty rect, and one that is not
    /// finite has no bound.
    pub(crate) fn bounds(self) -> Bounds {
        match self {
            Self::Nothing => Bounds::Finite(Rect::ZERO),
            Self::Rect(rect) => Bounds::Finite(rect),
            Self::Unbounded | Self::NonFinite => Bounds::Unbounded,
        }
    }
}

/// `rect` mapped by `matrix`, covered by a rect.
fn mapped(matrix: &Matrix4, rect: Rect<f64>) -> Reach {
    if !matrix.m.iter().all(|value| value.is_finite()) {
        return Reach::NonFinite;
    }
    // Most steps of a chain are placements and offsets: a translation maps a
    // rect to the same rect moved, which is what the general map computes
    // for it, corner for corner.
    if let Some((dx, dy)) = matrix.as_translation() {
        return Reach::rect(Rect::from_ltrb(
            rect.min.x + dx,
            rect.min.y + dy,
            rect.max.x + dx,
            rect.max.y + dy,
        ));
    }
    match DamageExtent::rect(rect).transformed(matrix).covering_rect() {
        Some(rect) => Reach::rect(rect),
        // A projective map past the camera has no bound.
        None => Reach::Unbounded,
    }
}

/// How far a blur that reaches `spread` in the space `matrix` maps does in the one it leads to,
/// along both axes alike: the renderer widens it by the longest stretch of the map. `None` under a
/// perspective, which bounds nothing drawn under it.
fn widened(matrix: &Matrix4, spread: f64) -> Option<f64> {
    if spread == 0.0 {
        return Some(0.0);
    }
    let blur = DamageExtent::Bounded {
        rect: Rect::ZERO,
        spread,
    };
    match blur.transformed(matrix) {
        DamageExtent::Bounded { spread, .. } => Some(spread),
        DamageExtent::Unbounded => None,
    }
}

/// `rect`, which holds what a scope draws with the reach `spread` of its blurs in it
/// ([`Scope::spread`]), mapped by `matrix` and covered by a rect. The mapped rect holds of a blur
/// what the map makes of `spread` along each axis: where it scales them apart, the rect grows by
/// the rest of what the blur reaches there ([`widened`]).
fn blurred(matrix: &Matrix4, rect: Rect<f64>, spread: f64) -> Reach {
    let out = mapped(matrix, rect);
    let Reach::Rect(held) = out else {
        return out;
    };
    if spread == 0.0 || scales_alike(matrix) {
        return out;
    }
    let Some(widest) = widened(matrix, spread) else {
        return Reach::Unbounded;
    };
    let rest = |stretch: f64| (widest - spread * stretch).max(0.0);
    let m = &matrix.m;
    let rest = (rest(m[0].abs() + m[4].abs()), rest(m[1].abs() + m[5].abs()));
    Reach::rect(outset(held, rest))
}

/// Where the pixels that show `scope` land under `ctm`, the map of a chain to the
/// surface whose moving translations carry `carried` device pixels: a rect a clip
/// may have cut ([`ToSurface::reached`]), mapped and covered by a rect, grown by
/// the scope's kernel and by those pixels.
fn landed(ctm: &Matrix4, scope: Scope, carried: f64) -> Reach {
    match scope.local {
        Reach::Rect(rect) => blurred(ctm, ToSurface::of(ctm).reached(rect), scope.spread)
            .spread(scope.kernel + carried),
        other => other,
    }
}

/// How a filter on a chain grows what it takes.
#[derive(Clone, Copy)]
enum Spread {
    /// By its reach under the chain's map: the chain ends on the surface.
    Reach,
    /// Not at all: a kernel carries it.
    Kernel,
}

/// `scope`, in the innermost space of `links` (listed outermost first), mapped
/// out through each of them to the surface, grown by its kernel and by what a
/// blur in it reaches along the shorter axis once mapped and before the links'
/// clips and filters: the spread of the filters and blurs inside it, which bounds
/// in a local space cannot hold. Each moving translation of the chain grows what
/// it holds by one device pixel more, the clips, filters and extents inside it
/// with the reach (ADR-0425 §3).
pub(crate) fn map_out_spread(links: &Links<'_>, scope: Scope) -> Reach {
    // The map from the space of each step that reads it (a clip, a filter,
    // an extent) into the outermost, in chain order, with the pixels the
    // moving translations outside it carry.
    let mut ctms: SmallVec<[(Matrix4, f64); 4]> = SmallVec::new();
    let mut ctm = Matrix4::IDENTITY;
    let mut carried = 0.0;
    for link in &links.steps {
        match link {
            Link::Clip(_) | Link::Filter(..) | Link::Extent(_) => ctms.push((ctm, carried)),
            Link::Hidden | Link::Everywhere => {}
            Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) => {
                if let Some(map) = links.map(link) {
                    map.after(&mut ctm);
                }
                carried += link.carried();
            }
        }
    }
    let mut out = landed(&ctm, scope, carried);
    for link in links.steps.iter().rev() {
        out = match *link {
            Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) => out,
            Link::Hidden => Reach::Nothing,
            Link::Everywhere => Reach::Unbounded,
            Link::Clip(_) | Link::Filter(..) | Link::Extent(_) => {
                let (ctm, carried) = ctms
                    .pop()
                    .expect("BUG: every clip, filter and extent of the chain has its map");
                match *link {
                    Link::Clip(clip) => clipped(out, pixels_of(mapped(&ctm, clip)).spread(carried)),
                    Link::Filter(filter, _) => filtered(filter, out, &ctm, Spread::Reach),
                    Link::Extent(rect) => out.union(mapped(&ctm, rect).spread(carried)),
                    _ => out,
                }
            }
        };
    }
    out
}

/// The whole device pixels a clip mapped to the surface touches, an
/// over-report for a hard clip, which snaps. The
/// renderer multiplies a pixel's coverage by an anti-aliased clip's, so content in a
/// pixel the clip's edge covers in part shows there even where its exact
/// geometry misses the clip.
fn pixels_of(clip: Reach) -> Reach {
    match clip {
        Reach::Rect(rect) => Reach::rect(flui_foundation::geometry::cover(rect)),
        other => other,
    }
}

/// `out` cut by `clip`, both in one space.
fn clipped(out: Reach, clip: Reach) -> Reach {
    match (out, clip) {
        (Reach::Rect(inside), Reach::Rect(clip)) => {
            inside.intersect(&clip).map_or(Reach::Nothing, Reach::rect)
        }
        (Reach::Unbounded, clip @ (Reach::Rect(_) | Reach::Nothing)) => clip,
        (Reach::Rect(_), Reach::Nothing) => Reach::Nothing,
        (out, _) => out,
    }
}

/// What `filter`, under `ctm`, makes of `out`: moved, and spread by its
/// reach when `spread` says so.
fn filtered(filter: &ImageFilter, out: Reach, ctm: &Matrix4, spread: Spread) -> Reach {
    match out {
        Reach::Rect(input) => match spread {
            Spread::Reach => footprint(filter, input, ctm),
            Spread::Kernel => moved(filter, input, ctm),
        }
        .map_or(Reach::Unbounded, Reach::rect),
        other => other,
    }
}

/// An effect a fold ([`Geometry::fold`]) is inside of.
struct OpenEffect<'v> {
    entry: EntryIndex,
    layer: &'v Layer,
    /// What it holds so far, in the space under its own map.
    inside: Scope,
    /// The map from that space to the surface.
    under: ToSurface,
    /// The map a follower resolved to, `None` for any other layer.
    resolution: Option<Result<Matrix4, Unresolved>>,
}

/// Why a follower draws nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unresolved {
    /// Unlinked and hidden, or a singular or non-finite chain.
    Hidden,
    /// Followers nest past [`MAX_FOLLOWER_NESTING`], or cycle through their
    /// leaders.
    TooDeep,
}

/// One step from an entry toward the surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Up {
    /// The effect at this address holds the entry below it.
    Effect(Address),
    /// The node's placement maps its content into its parent's.
    Place(NodeKey),
}

/// The node is not under the root, so nothing of it is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unattached;

/// What the follower resolutions of a patch's footprint report.
pub(crate) struct Watch<'v> {
    /// Every resolution, nested ones included.
    pub(crate) resolutions: Cell<u64>,
    /// Whether the patch touched or placed a node.
    pub(crate) changed: &'v dyn Fn(NodeKey) -> bool,
    /// Whether a resolution met a follower under [`LeaderClip::Hide`] with a
    /// changed node on its leader's branch: a clip there can show or hide it,
    /// and with it every follower whose chain passes through it, with no
    /// transform changed.
    pub(crate) hiding_changed: Cell<bool>,
}

/// Reads one version's geometry.
#[derive(Clone, Copy)]
pub(crate) struct Geometry<'v> {
    version: &'v VersionInner,
    /// What the resolutions it makes report, when a patch is being read.
    watch: Option<&'v Watch<'v>>,
    /// Whether a follower under [`LeaderClip::Hide`] whose leader's anchor a
    /// clip on the leader's chain leaves out resolves to nothing, as the
    /// renderer draws it. A footprint reader leaves it shown and over-reports.
    clip_hides: bool,
}

impl<'v> Geometry<'v> {
    pub(crate) fn new(version: &'v VersionInner) -> Self {
        Self {
            version,
            watch: None,
            clip_hides: false,
        }
    }

    /// A reader that resolves followers exactly as the renderer draws them,
    /// a leader clip that hides one included.
    pub(crate) fn shown(version: &'v VersionInner) -> Self {
        Self {
            version,
            watch: None,
            clip_hides: true,
        }
    }

    /// A reader whose follower resolutions report to `watch`.
    pub(crate) fn watching(version: &'v VersionInner, watch: &'v Watch<'v>) -> Self {
        Self {
            version,
            clip_hides: false,
            watch: Some(watch),
        }
    }

    pub(crate) fn record(self, key: NodeKey) -> &'v NodeRecord {
        self.version
            .record(key)
            .expect("BUG: geometry reads nodes of its own version")
    }

    /// Whether the root reaches `key`.
    pub(crate) fn is_attached(self, key: NodeKey) -> bool {
        let mut at = key;
        loop {
            match self.version.record(at).and_then(NodeRecord::parent) {
                Some(parent) => at = parent,
                None => return at == self.version.root && self.version.record(at).is_some(),
            }
        }
    }

    /// The leader a follower of `link` resolves against: the last attached
    /// one in the index. A published node no slot reaches draws nothing, so a
    /// leader in it never shadows the leader the scene draws, as
    /// [`SceneVersion::flatten`](super::SceneVersion::flatten) leaves it out.
    pub(crate) fn leader(self, link: LayerLink) -> Option<Address> {
        self.version
            .links
            .get(link.id())?
            .leaders
            .iter()
            .rev()
            .copied()
            .find(|leader| self.is_attached(leader.node))
    }

    /// `key` and every node above it.
    pub(crate) fn path_up(self, key: NodeKey) -> impl Iterator<Item = NodeKey> + 'v {
        let version = self.version;
        std::iter::successors(Some(key), move |&at| {
            version.record(at).and_then(NodeRecord::parent)
        })
    }

    /// The links from the surface into `key`'s content space: the root's
    /// placement, then each slot's effects and placement down to `key`.
    pub(crate) fn node_links(
        self,
        key: NodeKey,
        out: &mut Links<'v>,
        nesting: usize,
    ) -> Result<(), Unattached> {
        // Each node on the way up with its record, read once.
        let mut path: SmallVec<[(NodeKey, &'v NodeRecord); 16]> = SmallVec::new();
        let mut at = key;
        let mut record = self.version.record(at).ok_or(Unattached)?;
        loop {
            path.push((at, record));
            let Some(parent) = record.parent() else {
                break;
            };
            at = parent;
            record = self.version.record(at).ok_or(Unattached)?;
        }
        if at != self.version.root {
            return Err(Unattached);
        }
        // The root's placement offsets the whole scene, as `flatten` draws it.
        out.push(Link::Translate(record.placement().offset()));
        for pair in path.windows(2).rev() {
            let ((child, child_record), (parent, parent_record)) = (pair[0], pair[1]);
            let slot = parent_record
                .content()
                .slot_entry(child)
                .expect("BUG: a node's parent names it in a slot");
            self.record_content_links(parent, parent_record, slot, out, nesting);
            out.push(Link::Translate(child_record.placement().offset()));
        }
        Ok(())
    }

    /// The links of the effects above `entry` in `key`'s content, outermost
    /// first.
    pub(crate) fn content_links(
        self,
        key: NodeKey,
        entry: EntryIndex,
        out: &mut Links<'v>,
        nesting: usize,
    ) {
        self.record_content_links(key, self.record(key), entry, out, nesting);
    }

    /// [`Self::content_links`] of `key`, whose record the caller holds.
    fn record_content_links(
        self,
        key: NodeKey,
        record: &'v NodeRecord,
        entry: EntryIndex,
        out: &mut Links<'v>,
        nesting: usize,
    ) {
        let content = record.content();
        let mut above: SmallVec<[EntryIndex; 8]> = SmallVec::new();
        let mut at = content.entries()[entry.get()].parent();
        while let Some(effect) = at {
            above.push(effect);
            at = content.entries()[effect.get()].parent();
        }
        for &effect in above.iter().rev() {
            if let Some(layer) = content.effect_layer(effect) {
                self.effect_links(
                    layer,
                    Address {
                        node: key,
                        entry: effect,
                    },
                    out,
                    nesting,
                );
            }
        }
    }

    /// The links `layer`, at `at`, puts between its parent's space and its
    /// children's: its map first, then what it does inside it.
    pub(crate) fn effect_links(
        self,
        layer: &'v Layer,
        at: Address,
        out: &mut Links<'v>,
        nesting: usize,
    ) {
        self.effect_links_resolved(layer, at, out, nesting, None);
    }

    /// [`Self::effect_links`], with a follower's map already resolved when
    /// `resolution` holds it.
    fn effect_links_resolved(
        self,
        layer: &'v Layer,
        at: Address,
        out: &mut Links<'v>,
        nesting: usize,
        resolution: Option<Result<Matrix4, Unresolved>>,
    ) {
        let follows = matches!(layer, Layer::Follower(_))
            .then(|| resolution.unwrap_or_else(|| self.resolve(at, nesting)));
        layer_links(layer, Some(at), follows, out);
    }

    /// What the scope of `start` (an entry and, for an effect, every entry
    /// under it; `None` for the whole content) of `key` draws in the space
    /// that holds it (`key`'s own space for a top-level entry), and how far,
    /// in device pixels, the filters among them spread it once mapped to the
    /// surface (`device_spread`), slotted subtrees included.
    ///
    /// Only the scope's effects and slots are folded: each effect's inside
    /// starts from the union of its direct chunks, and the whole content's
    /// from that of its top-level chunks, which the content holds. One pass in
    /// paint order keeps the effects open around the entry it reads
    /// ([`Self::fold`]), so a chain of effects of any depth costs no call
    /// stack. `outer` is the map to the surface from the space that holds the
    /// scope, or [`ToSurface::STORED`] for a bound a version stores, which holds
    /// whatever stands above.
    fn scope(
        self,
        key: NodeKey,
        start: Option<EntryIndex>,
        filters: Option<&mut Vec<(EntryIndex, Scope)>>,
        outer: ToSurface,
    ) -> Scope {
        let content = self.record(key).content();
        let entries = content.entries();
        let all = content.structural();
        let (structural, first_effect, whole, floor) = match start {
            None => (all, 0, content.top_chunks(), 0),
            Some(entry) => match &entries[entry.get()] {
                Entry::Chunk { chunk, .. } => return chunk.scope(),
                Entry::Slot { node, .. } => return self.slot_scope(node.key()),
                Entry::Effect { .. } => {
                    let position = content
                        .effect_position(entry)
                        .expect("BUG: an effect entry is among its content's effects");
                    let end = content.effect_scope(position).end();
                    let from = all.partition_point(|index| *index < entry);
                    let to = all.partition_point(|index| index.get() < end);
                    (&all[from..to], position, Scope::EMPTY, entry.get())
                }
            },
        };
        self.fold(key, structural, first_effect, whole, floor, filters, outer)
    }

    /// What the effect `entry` of `key` holds, in the space under its own
    /// map: its direct chunks and every entry under it. The scope of the
    /// effect is this taken through the effect's own links, so two versions
    /// whose effect differs and whose inside does not fold it once.
    pub(crate) fn effect_inside(self, key: NodeKey, entry: EntryIndex) -> Scope {
        let content = self.record(key).content();
        let position = content
            .effect_position(entry)
            .expect("BUG: an effect entry is among its content's effects");
        let scope = content.effect_scope(position);
        let all = content.structural();
        let from = all.partition_point(|index| *index <= entry);
        let to = all.partition_point(|index| index.get() < scope.end());
        self.fold(
            key,
            &all[from..to],
            position + 1,
            scope.level.chunks,
            entry.get() + 1,
            None,
            // One inside serves both versions, whose chains differ, so it is
            // folded as a bound is stored, for a chain not known.
            ToSurface::STORED,
        )
    }

    /// Folds `structural`, the effects and slots of one scope, into `whole`:
    /// an entry whose parent is at or after `floor` joins its parent's
    /// inside, any other joins `whole`. `first_effect` is the position of the
    /// first effect among them. `outer` is the map to the surface from the
    /// space holding `whole` (see [`Self::scope`]).
    ///
    /// Entries stand in paint order, so an effect's scope is the run after
    /// it: one pass keeps the effects open around the entry it reads, and a
    /// scope of any length costs the room of its nesting.
    #[expect(
        clippy::too_many_arguments,
        reason = "the fold's slice, its floor and its outer map come from two callers that \
                  each fix them differently"
    )]
    fn fold(
        self,
        key: NodeKey,
        structural: &[EntryIndex],
        first_effect: usize,
        mut whole: Scope,
        floor: usize,
        mut filters: Option<&mut Vec<(EntryIndex, Scope)>>,
        outer: ToSurface,
    ) -> Scope {
        let content = self.record(key).content();
        let entries = content.entries();
        let mut open: SmallVec<[OpenEffect<'v>; 4]> = SmallVec::new();
        // Leaves the innermost open effect: its inside, through its own
        // links, joins what holds it.
        let mut leave = |open: &mut SmallVec<[OpenEffect<'v>; 4]>, whole: &mut Scope| {
            let Some(left) = open.pop() else {
                return;
            };
            if let Layer::ImageFilter(_) = left.layer
                && let Some(filters) = filters.as_deref_mut()
            {
                filters.push((left.entry, left.inside));
            }
            let mut links = Links::new();
            let at = Address {
                node: key,
                entry: left.entry,
            };
            self.effect_links_resolved(left.layer, at, &mut links, 0, left.resolution);
            let (into, to) = match open.last_mut() {
                Some(parent) => (&mut parent.inside, parent.under),
                None => (whole, outer),
            };
            *into = into.join(left.inside.through(&links, to));
        };
        let mut nodes = self.version.nodes.reader();
        let mut next_effect = first_effect;
        for &index in structural {
            let entry = &entries[index.get()];
            let parent = entry.parent().filter(|parent| parent.get() >= floor);
            while open.last().is_some_and(|open| Some(open.entry) != parent) {
                leave(&mut open, &mut whole);
            }
            match entry {
                Entry::Effect { .. } => {
                    let layer = content.layer_at(next_effect);
                    // A follower resolves once here, for its map and its
                    // links.
                    let resolution = matches!(layer, Layer::Follower(_)).then(|| {
                        self.resolve(
                            Address {
                                node: key,
                                entry: index,
                            },
                            0,
                        )
                    });
                    let map = match (layer, &resolution) {
                        (Layer::Transform(transform), _) => Some(Map::of(transform)),
                        (_, Some(Ok(resolved))) => Some(Map::Matrix(*resolved)),
                        _ => None,
                    };
                    open.push(OpenEffect {
                        entry: index,
                        layer,
                        inside: content.effect_scope(next_effect).level.chunks,
                        under: open.last().map_or(outer, |parent| parent.under).inside(map),
                        resolution,
                    });
                    next_effect += 1;
                }
                Entry::Slot { node, .. } => {
                    let child = nodes
                        .get(node.key().table_key())
                        .filter(|record| record.is(node.key()))
                        .expect("BUG: a slot's node is in its version");
                    let into = open.last_mut().map_or(&mut whole, |open| &mut open.inside);
                    *into = into.join(Scope::slotted(child));
                }
                // The structural entries hold no chunk.
                Entry::Chunk { .. } => {}
            }
        }
        while !open.is_empty() {
            leave(&mut open, &mut whole);
        }
        whole
    }

    /// What the child boundary `child` slotted here draws, in its parent's
    /// space, from its stored bounds.
    pub(crate) fn slot_scope(self, child: NodeKey) -> Scope {
        Scope::slotted(self.record(child))
    }

    /// Whether the child boundary `child` draws the same in its parent's
    /// space under both versions: its placement and what its version stores of its
    /// subtree, from which its slot's scope is read.
    pub(crate) fn same_slot(self, other: Geometry<'_>, child: NodeKey) -> bool {
        match (self.version.record(child), other.version.record(child)) {
            (Some(one), Some(two)) => {
                one.placement() == two.placement() && one.scope() == two.scope()
            }
            _ => false,
        }
    }

    /// What `key`'s content and subtree change, in its own space, from its
    /// children's stored bounds, and its filters' device kernel.
    pub(crate) fn subtree_scope(self, key: NodeKey) -> Scope {
        self.scope(key, None, None, ToSurface::STORED)
    }

    /// How many effects and slots [`Self::subtree_scope`] of `key` folds.
    pub(crate) fn structural_len(self, key: NodeKey) -> usize {
        self.record(key).content().structural().len()
    }

    /// A landing of `key`'s entries under this version; `fold` lands its
    /// chunks through the node's chain folded once.
    pub(crate) fn landing(self, key: NodeKey, fold: bool) -> ContentLanding<'v> {
        ContentLanding {
            geometry: self,
            key,
            fold,
            chain: NodeChain::Unread,
            under: None,
            scratch: Links::new(),
            chains: 0,
        }
    }

    /// Where `entry` of `key` and its scope land on the surface; nothing when
    /// the node is not attached.
    pub(crate) fn entry_reach(self, key: NodeKey, entry: EntryIndex) -> Reach {
        let mut links = Links::new();
        if self.node_links(key, &mut links, 0).is_err() {
            return Reach::Nothing;
        }
        self.content_links(key, entry, &mut links, 0);
        let scope = self.scope(key, Some(entry), None, ToSurface::through(&links));
        map_out_spread(&links, scope)
    }

    /// The links from the surface into the space that holds `entry` of
    /// `key`: the node's chain, then the effects above the entry; `None`
    /// when the node is not attached.
    pub(crate) fn entry_chain(self, key: NodeKey, entry: EntryIndex) -> Option<Links<'v>> {
        let mut links = Links::new();
        self.node_links(key, &mut links, 0).ok()?;
        self.content_links(key, entry, &mut links, 0);
        Some(links)
    }

    /// Where the effect `entry` of `key` and its scope land on the surface,
    /// given what it holds under its own map ([`Self::effect_inside`]) and
    /// the chain into the space that holds it ([`Self::entry_chain`]).
    pub(crate) fn effect_reach(
        self,
        chain: &Links<'_>,
        key: NodeKey,
        entry: EntryIndex,
        inside: Scope,
    ) -> Reach {
        let mut own = Links::new();
        if let Some(layer) = self.record(key).content().effect_layer(entry) {
            self.effect_links(layer, Address { node: key, entry }, &mut own, 0);
        }
        let scope = inside.through(&own, ToSurface::through(chain));
        map_out_spread(chain, scope)
    }

    /// The node whose content slots `key`.
    pub(crate) fn parent(self, key: NodeKey) -> Option<NodeKey> {
        self.version.record(key).and_then(NodeRecord::parent)
    }

    /// Whether `key`'s content holds a follower, whose transform each
    /// version resolves on its own.
    pub(crate) fn holds_followers(self, key: NodeKey) -> bool {
        self.version.record(key).is_some_and(|record| {
            record
                .content()
                .links()
                .iter()
                .any(|(_, role, _)| *role == LinkRole::Follower)
        })
    }

    /// Where `key`'s subtree lands on the surface, from its stored bounds;
    /// nothing when it is not attached.
    pub(crate) fn subtree_reach(self, key: NodeKey) -> Reach {
        let mut links = Links::new();
        if self.node_links(key, &mut links, 0).is_err() {
            return Reach::Nothing;
        }
        map_out_spread(&links, self.record(key).scope())
    }

    /// The map from the space under the effect at `at` (its own map applied)
    /// to the surface; `None` when nothing there is drawn.
    pub(crate) fn effect_ctm(self, at: Address) -> Option<Matrix4> {
        let mut links = Links::new();
        self.node_links(at.node, &mut links, 0).ok()?;
        self.content_links(at.node, at.entry, &mut links, 0);
        if let Some(layer) = self.record(at.node).content().effect_layer(at.entry) {
            self.effect_links(layer, at, &mut links, 0);
        }
        product(&links).ok()
    }

    /// What each foreground image filter of `key` takes in, on the surface
    /// and unclipped, with the map under it, from one fold of the content;
    /// `reads` counts the entries the fold covers. A filter whose space
    /// nothing draws in is left out.
    pub(crate) fn filter_inputs(
        self,
        key: NodeKey,
        reads: &mut u64,
    ) -> SmallVec<[(Address, Matrix4, Reach); 4]> {
        let entries = self.record(key).content().entries().len();
        let mut filters = Vec::new();
        self.scope(key, None, Some(&mut filters), ToSurface::STORED);
        *reads = reads.saturating_add(u64::try_from(entries).unwrap_or(u64::MAX));
        filters
            .into_iter()
            .filter_map(|(entry, inside)| {
                let at = Address { node: key, entry };
                let ctm = self.effect_ctm(at)?;
                Some((at, ctm, landed(&ctm, inside, 0.0)))
            })
            .collect()
    }

    /// The transform the follower at `at` applies to its children so their
    /// content lands on its leader: `F⁻¹ · L · translate(linked_offset)`,
    /// with `F` the map of the follower's parent space and `L` the leader's,
    /// its own offset applied, both from their lowest common ancestor. This is
    /// `resolve_follower_transform`'s rule (ADR-0276), its nesting counted
    /// the same way. A leader clip that hides the follower is not consulted: a
    /// footprint that shows a hidden follower over-reports, and a watching
    /// reader reports each one under `LeaderClip::Hide` whose leader's branch
    /// the patch changed, this one or one on either chain.
    pub(crate) fn resolve(self, at: Address, nesting: usize) -> Result<Matrix4, Unresolved> {
        if let Some(watch) = self.watch {
            watch
                .resolutions
                .set(watch.resolutions.get().saturating_add(1));
        }
        if nesting > MAX_FOLLOWER_NESTING {
            return Err(Unresolved::TooDeep);
        }
        // A follower on either chain resolves one level deeper, as
        // `resolve_follower_transform` counts it.
        let chains = nesting + 1;
        let Some(Layer::Follower(follower)) = self.record(at.node).content().effect_layer(at.entry)
        else {
            return Err(Unresolved::Hidden);
        };
        let unlinked = || {
            if follower.show_when_unlinked() {
                let offset = follower.target_offset();
                finite(Matrix4::translation(offset.dx, offset.dy, 0.0))
            } else {
                Err(Unresolved::Hidden)
            }
        };
        let Some(leader_at) = self.leader(follower.link()) else {
            return unlinked();
        };
        let Some(Layer::Leader(leader)) = self
            .record(leader_at.node)
            .content()
            .effect_layer(leader_at.entry)
        else {
            return unlinked();
        };
        if let Some(watch) = self.watch
            && follower.leader_clip() == LeaderClip::Hide
            && self.path_up(leader_at.node).any(watch.changed)
        {
            watch.hiding_changed.set(true);
        }
        if self.is_inside(leader_at, at) {
            tracing::warn!(
                "a leader is inside its follower's subtree (a leader must precede its \
                 follower in paint order); using the unlinked contract",
            );
            return unlinked();
        }
        // Both chains stop at the lowest common ancestor, as
        // `resolve_follower_transform` walks them: the shared part would
        // cancel, and resolving the followers on it again for each chain
        // multiplies the work by every level of nesting.
        let Ok(mut leader_up) = self.ancestry(leader_at) else {
            return unlinked();
        };
        leader_up.insert(0, Up::Effect(leader_at));
        let mut follower_up = self.ancestry(at).map_err(|Unattached| Unresolved::Hidden)?;
        while leader_up.last().is_some() && leader_up.last() == follower_up.last() {
            leader_up.pop();
            follower_up.pop();
        }
        if self.clip_hides && follower.leader_clip() == LeaderClip::Hide {
            self.admit_anchor(
                &leader_up,
                follower.leader_anchor().along_size(leader.size()),
                chains,
            )?;
        }
        let mut leader_links = Links::new();
        self.up_links(&leader_up, &mut leader_links, chains);
        let mut follower_links = Links::new();
        self.up_links(&follower_up, &mut follower_links, chains);
        let leader_ctm = product(&leader_links)?;
        let follower_ctm = product(&follower_links)?;
        let linked = follower.linked_offset(leader.size());
        let transform = invert(&follower_ctm).ok_or(Unresolved::Hidden)?
            * leader_ctm
            * Matrix4::translation(linked.dx, linked.dy, 0.0);
        invert(&transform).ok_or(Unresolved::Hidden)?;
        finite(transform)
    }

    /// The steps above the entry at `at` up to the surface, innermost first:
    /// each effect over it in its node, the node's placement, then the
    /// effects over the slot that names it, and so on to the root's
    /// placement.
    fn ancestry(self, at: Address) -> Result<SmallVec<[Up; 16]>, Unattached> {
        let mut steps = SmallVec::new();
        let (mut node, mut entry) = (at.node, at.entry);
        loop {
            let content = self.record(node).content();
            let mut above = content.entries()[entry.get()].parent();
            while let Some(effect) = above {
                steps.push(Up::Effect(Address {
                    node,
                    entry: effect,
                }));
                above = content.entries()[effect.get()].parent();
            }
            steps.push(Up::Place(node));
            match self.version.slot_of(node) {
                Some(slot) => (node, entry) = (slot.node, slot.entry),
                None if node == self.version.root => return Ok(steps),
                None => return Err(Unattached),
            }
        }
    }

    /// Whether the nodes over the entry at `at` tell where it is drawn: the root reaches it,
    /// through no follower, whose place another leader's chain tells too.
    pub(crate) fn stands_by_its_chain(self, at: Address) -> bool {
        let (mut node, mut entry) = (at.node, at.entry);
        loop {
            let content = self.record(node).content();
            let mut above = content.entries()[entry.get()].parent();
            while let Some(effect) = above {
                if let Some(Layer::Follower(_)) = content.effect_layer(effect) {
                    return false;
                }
                above = content.entries()[effect.get()].parent();
            }
            let Some(slot) = self.version.slot_of(node) else {
                return node == self.version.root;
            };
            (node, entry) = (slot.node, slot.entry);
        }
    }

    /// Where the leader publishing `link` has its top-left corner on the
    /// surface: `None` without an attached leader, or when its chain is
    /// singular, not finite or holds a follower that resolves to nothing.
    pub(crate) fn leader_origin(self, link: LayerLink) -> Option<Point<f64>> {
        let at = self.leader(link)?;
        let mut steps = self.ancestry(at).ok()?;
        steps.insert(0, Up::Effect(at));
        let mut links = Links::new();
        // A follower on the chain resolves one level deep, as `leader_origin`
        // over a layer tree counts it.
        self.up_links(&steps, &mut links, 1);
        let (x, y) = product(&links).ok()?.project_plane_point(0.0, 0.0)?;
        (x.is_finite() && y.is_finite()).then(|| Point::new(x, y))
    }

    /// The map from the local space of the leader publishing `link` onto the
    /// surface, and the part of the surface the clips on its chain leave it,
    /// read over the chain [`Self::leader_origin`] reads: `None` without an
    /// attached leader, when the chain is not finite or holds a follower
    /// that resolves to nothing, and when a clip on it has no rect on the
    /// surface: one that is not finite, or one a perspective puts partly at
    /// or behind the eye. That last refusal is conservative: a reader of the
    /// clip is never told the leader is unclipped where the scene cannot say.
    pub(crate) fn leader_placement(self, link: LayerLink) -> Option<LeaderPlacement> {
        let at = self.leader(link)?;
        let mut steps = self.ancestry(at).ok()?;
        steps.insert(0, Up::Effect(at));
        let mut links = Links::new();
        self.up_links(&steps, &mut links, 1);
        // Each clip is mapped onto the surface by the steps outside it and
        // cut from what the clips outside it left, as the renderer applies
        // them, a clip under a rotation by the rect that covers it.
        let mut ctm = Matrix4::IDENTITY;
        let mut clip: Option<Rect<f64>> = None;
        for link in &links.steps {
            match *link {
                Link::Clip(rect) => {
                    let on_surface = clip_on_surface(&ctm, rect)?;
                    clip = Some(clip.map_or(on_surface, |outer| {
                        outer
                            .intersect(&on_surface)
                            .filter(|left| left.width() > 0.0 && left.height() > 0.0)
                            .unwrap_or(Rect::ZERO)
                    }));
                }
                Link::Hidden => return None,
                Link::Filter(..) | Link::Extent(_) | Link::Everywhere => {}
                Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) => {
                    if let Some(map) = links.map(link) {
                        map.after(&mut ctm);
                    }
                }
            }
        }
        let transform = finite(ctm).ok()?;
        Some(LeaderPlacement { transform, clip })
    }

    /// Whether every clip above the leader on its chain (`steps`, innermost
    /// first and the leader itself first of all) admits the leader's anchor
    /// point, projected through the chain below that clip, as
    /// `resolve_follower_transform` tests it: `Hidden` when one leaves it out.
    fn admit_anchor(self, steps: &[Up], anchor: Offset, nesting: usize) -> Result<(), Unresolved> {
        let mut chain = Matrix4::IDENTITY;
        for (index, step) in steps.iter().enumerate() {
            let mut links = Links::new();
            match *step {
                Up::Place(node) => {
                    links.push(Link::Translate(self.record(node).placement().offset()));
                }
                Up::Effect(at) => {
                    let Some(layer) = self.record(at.node).content().effect_layer(at.entry) else {
                        continue;
                    };
                    if index > 0 {
                        let (x, y) = chain
                            .project_plane_point(anchor.dx, anchor.dy)
                            .ok_or(Unresolved::Hidden)?;
                        if !layer.clip_admits(Point::new(x, y)) {
                            return Err(Unresolved::Hidden);
                        }
                    }
                    self.effect_links(layer, at, &mut links, nesting);
                }
            }
            chain = product(&links)? * chain;
        }
        Ok(())
    }

    /// The links of `steps` (innermost first), outermost first.
    fn up_links(self, steps: &[Up], out: &mut Links<'v>, nesting: usize) {
        for step in steps.iter().rev() {
            match *step {
                Up::Place(node) => {
                    out.push(Link::Translate(self.record(node).placement().offset()));
                }
                Up::Effect(at) => {
                    if let Some(layer) = self.record(at.node).content().effect_layer(at.entry) {
                        self.effect_links(layer, at, out, nesting);
                    }
                }
            }
        }
    }

    /// Whether the entry at `inner` lies in the scope of the effect at
    /// `outer`, in its own content or in a boundary a slot of that scope
    /// names.
    fn is_inside(self, inner: Address, outer: Address) -> bool {
        let (mut node, mut entry) = (inner.node, inner.entry);
        loop {
            if node == outer.node {
                return in_scope(self.record(node).content(), entry, outer.entry);
            }
            let Some(slot) = self.version.slot_of(node) else {
                return false;
            };
            (node, entry) = (slot.node, slot.entry);
        }
    }
}

/// `clip`, in the space `ctm` maps onto the surface, as the rect of the
/// surface that covers it: `Rect::ZERO` when it covers nothing, and `None`
/// when the surface has no rect for it: a clip that is not finite, or one a
/// perspective puts partly at or behind the eye. A perspective with every
/// corner in front of the eye maps the clip to the convex quad its corners
/// project to, which the rect over those corners covers.
fn clip_on_surface(ctm: &Matrix4, clip: Rect<f64>) -> Option<Rect<f64>> {
    match mapped(ctm, clip) {
        Reach::Rect(rect) => return Some(rect),
        Reach::Nothing => return Some(Rect::ZERO),
        Reach::NonFinite => return None,
        // `mapped` bounds no projective map: project the corners here.
        Reach::Unbounded => {}
    }
    let m = &ctm.m;
    let mut covering: Option<Rect<f64>> = None;
    for (x, y) in [
        (clip.left(), clip.top()),
        (clip.right(), clip.top()),
        (clip.left(), clip.bottom()),
        (clip.right(), clip.bottom()),
    ] {
        let w = m[3] * x + m[7] * y + m[15];
        if !(w.is_finite() && w > 0.0) {
            return None;
        }
        let (px, py) = (
            (m[0] * x + m[4] * y + m[12]) / w,
            (m[1] * x + m[5] * y + m[13]) / w,
        );
        if !(px.is_finite() && py.is_finite()) {
            return None;
        }
        let corner = Rect::from_ltrb(px, py, px, py);
        covering = Some(covering.map_or(corner, |covering| covering.union(&corner)));
    }
    let covering = covering?;
    Some(if covering.width() > 0.0 && covering.height() > 0.0 {
        covering
    } else {
        Rect::ZERO
    })
}

/// The map `links`, outermost first, lead out through.
fn product(links: &Links<'_>) -> Result<Matrix4, Unresolved> {
    let mut ctm = Matrix4::IDENTITY;
    for link in &links.steps {
        match link {
            Link::Hidden => return Err(Unresolved::Hidden),
            Link::Clip(_) | Link::Filter(..) | Link::Extent(_) | Link::Everywhere => {}
            Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) => {
                if let Some(map) = links.map(link) {
                    map.after(&mut ctm);
                }
            }
        }
    }
    finite(ctm)
}

fn finite(transform: Matrix4) -> Result<Matrix4, Unresolved> {
    if transform.m.iter().all(|value| value.is_finite()) {
        Ok(transform)
    } else {
        Err(Unresolved::Hidden)
    }
}

/// Whether `entry` sits under `effect` in `content`.
fn in_scope(content: &BoundaryContent, entry: EntryIndex, effect: EntryIndex) -> bool {
    let mut at = content.entries()[entry.get()].parent();
    while let Some(parent) = at {
        if parent == effect {
            return true;
        }
        at = content.entries()[parent.get()].parent();
    }
    false
}

/// The links `layer` puts between its parent's space and its children's: its
/// map first, then what it does inside it. `follows` is the map a follower
/// resolved to, `None` for any other layer, and `at` the layer's entry, which
/// a filter's step names.
fn layer_links<'v>(
    layer: &'v Layer,
    at: Option<Address>,
    follows: Option<Result<Matrix4, Unresolved>>,
    out: &mut Links<'v>,
) {
    match (layer, follows) {
        (Layer::Transform(transform), _) => {
            out.push(Link::Matrix(transform));
            // A track moves what is inside with time alone: it can land anywhere the
            // clips outside it allow, so no cull drops it and a change to it reaches
            // them all (ADR-0439 §5).
            if transform.track().is_some() {
                out.push(Link::Everywhere);
            }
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

/// A step of a chain that reads a space other than the innermost, already
/// mapped to the surface: what [`map_out_spread`] applies on its way out.
#[derive(Debug, Clone, Copy)]
enum Outer {
    /// Cut by this rect; consecutive clips are held as their intersection,
    /// which cuts as they do one after another.
    Clip(Reach),
    /// Spread or moved by the image filter at this entry, under the map of its
    /// space. Naming the entry rather than borrowing the filter lets
    /// [`Steps`] outlive a single version borrow in a reusable scratch buffer.
    Filter(Address, Matrix4),
    /// Joined with this rect.
    Extent(Reach),
    /// Grown to every pixel the clips outside allow.
    Everywhere,
    /// Nothing inside is drawn.
    Hidden,
}

/// The steps of the chains into one space and the spaces it lies in: each
/// with the next one out, so a chain holds the steps it shares with the
/// chains around it once, and entering a space writes its own steps alone.
#[derive(Debug, Clone, Default)]
pub(crate) struct Steps(SmallVec<[(Outer, Option<u32>); 4]>);

impl Steps {
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Forgets every step after the first `len`: those of the spaces left.
    pub(crate) fn truncate(&mut self, len: usize) {
        self.0.truncate(len);
    }

    /// Appends `step` inside the step at `outward`; answers where it stands.
    fn push(&mut self, step: Outer, outward: Option<u32>) -> u32 {
        let at = u32::try_from(self.0.len())
            .expect("BUG: a chain has fewer steps than its version has entries");
        self.0.push((step, outward));
        at
    }

    fn get(&self, at: u32) -> &(Outer, Option<u32>) {
        // u32 to usize widens on every target FLUI builds for.
        &self.0[at as usize]
    }
}

/// The chain from the surface into a space, folded: the map into it and the
/// innermost of the [`Steps`] outside it that cut, spread or grow what it
/// draws.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chain {
    ctm: Matrix4,
    /// The device pixels the moving translations of the chain carry, one
    /// each (ADR-0425 §3): what the space holds lands up to this far from its
    /// true place.
    carried: f64,
    innermost: Option<u32>,
}

/// Two clips that cut `out` one after another, as one.
fn meet(outer: Reach, inner: Reach) -> Reach {
    match (outer, inner) {
        (Reach::Rect(a), Reach::Rect(b)) => a.intersect(&b).map_or(Reach::Nothing, Reach::rect),
        (Reach::Nothing, _) | (_, Reach::Nothing) => Reach::Nothing,
        (Reach::Unbounded | Reach::NonFinite, clip)
        | (clip, Reach::Unbounded | Reach::NonFinite) => clip,
    }
}

impl Chain {
    /// The surface's own: nothing maps, cuts or grows.
    pub(crate) const SURFACE: Self = Self {
        ctm: Matrix4::IDENTITY,
        carried: 0.0,
        innermost: None,
    };

    /// The chain into the space `links`, outermost first, lead to from this
    /// one, its steps appended to `steps`, in the order and arithmetic
    /// [`map_out_spread`] uses.
    pub(crate) fn extend(mut self, links: &Links<'_>, steps: &mut Steps) -> Self {
        for link in &links.steps {
            let step = match *link {
                Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) => {
                    if let Some(map) = links.map(link) {
                        map.after(&mut self.ctm);
                    }
                    self.carried += link.carried();
                    continue;
                }
                Link::Clip(clip) => {
                    let clip = pixels_of(mapped(&self.ctm, clip)).spread(self.carried);
                    if let Some(&(Outer::Clip(outer), outward)) =
                        self.innermost.map(|at| steps.get(at))
                    {
                        self.innermost = Some(steps.push(Outer::Clip(meet(outer, clip)), outward));
                        continue;
                    }
                    Outer::Clip(clip)
                }
                Link::Filter(_, at) => Outer::Filter(
                    at.expect("BUG: the links of a version name each filter's entry"),
                    self.ctm,
                ),
                Link::Extent(rect) => Outer::Extent(mapped(&self.ctm, rect).spread(self.carried)),
                Link::Everywhere => Outer::Everywhere,
                Link::Hidden => Outer::Hidden,
            };
            self.innermost = Some(steps.push(step, self.innermost));
        }
        self
    }

    /// The chain into the own space of a boundary placed at `placement` in
    /// this one's.
    pub(crate) fn placed(mut self, placement: Placement) -> Self {
        Map::Translate(placement.offset()).after(&mut self.ctm);
        self
    }

    /// Where `scope`, in the chain's space, lands on the surface: mapped,
    /// grown by its kernel and the pixels the chain's moving translations
    /// carry, then through the steps outside it.
    pub(crate) fn lands(&self, geometry: Geometry<'_>, steps: &Steps, scope: Scope) -> Reach {
        let landed = landed(&self.ctm, scope, self.carried);
        self.outward(geometry, steps, landed)
    }

    /// `out`, cut, spread or grown by the steps outside this chain,
    /// innermost first.
    fn outward(&self, geometry: Geometry<'_>, steps: &Steps, mut out: Reach) -> Reach {
        let mut next = self.innermost;
        while let Some(at) = next {
            let (step, outward) = steps.get(at);
            out = match *step {
                Outer::Clip(clip) => clipped(out, clip),
                Outer::Filter(at, ctm) => {
                    match geometry.record(at.node).content().effect_layer(at.entry) {
                        Some(Layer::ImageFilter(layer)) => {
                            filtered(layer.filter(), out, &ctm, Spread::Reach)
                        }
                        _ => unreachable!("BUG: a folded filter step names its image filter entry"),
                    }
                }
                Outer::Extent(extent) => out.union(extent),
                Outer::Everywhere => Reach::Unbounded,
                Outer::Hidden => Reach::Nothing,
            };
            next = *outward;
        }
        out
    }
}

/// A [`Chain`] into one node's content space with the steps outside it, for
/// a reader that lands a node or its entries on their own. A walk of a whole
/// scene shares the steps instead ([`super::cull`]).
#[derive(Debug, Clone)]
pub(crate) struct Folded {
    key: NodeKey,
    chain: Chain,
    steps: Steps,
}

impl Folded {
    /// `key`'s, from the root: its node chain ([`Geometry::node_links`])
    /// folded; `None` when the node is not attached.
    pub(crate) fn of(geometry: Geometry<'_>, key: NodeKey) -> Option<Self> {
        let mut links = Links::new();
        geometry.node_links(key, &mut links, 0).ok()?;
        let mut steps = Steps::default();
        let chain = Chain::SURFACE.extend(&links, &mut steps);
        Some(Self { key, chain, steps })
    }

    /// Where the subtree of `child`, slotted in the space this chain leads
    /// into, lands on the surface, from its stored bounds: what
    /// [`Geometry::subtree_reach`] answers, without building the child's own
    /// chain.
    fn placed_reach(&self, geometry: Geometry<'_>, child: NodeKey) -> Reach {
        let record = geometry.record(child);
        self.chain
            .placed(record.placement())
            .lands(geometry, &self.steps, record.scope())
    }

    /// The chain the entries under `entry`'s parent land through: this one
    /// with the effects above `entry` inside it, or `None` when no effect
    /// above it changes this chain. [`Self::content_reach`] of it lands
    /// bounds in that space. `scratch` is a buffer the caller keeps between
    /// calls.
    fn entry_chain<'v>(
        &self,
        geometry: Geometry<'v>,
        entry: EntryIndex,
        scratch: &mut Links<'v>,
    ) -> Option<Self> {
        scratch.clear();
        geometry.content_links(self.key, entry, scratch, 0);
        if scratch.steps.is_empty() {
            return None;
        }
        let mut inner = self.clone();
        inner.chain = inner.chain.extend(scratch, &mut inner.steps);
        Some(inner)
    }

    /// Where `draws`, in this node's content space with no effect above it, lands on the
    /// surface.
    fn content_reach(&self, geometry: Geometry<'_>, draws: Scope) -> Reach {
        self.chain.lands(geometry, &self.steps, draws)
    }
}

/// Lands the entries of one node's content under one version, for a pass
/// that lands many of them. A chunk lands through the node's chain, folded
/// the first time one asks, and the effects above it, folded inside that
/// chain once for each run of chunks under one effect, so `k` chunks of one
/// content walk up to the root once, not `k` times. Any other entry, and
/// every entry of a landing made with `fold` off, lands through its own
/// chain ([`Geometry::entry_reach`]), which the folded one must equal.
pub(crate) struct ContentLanding<'v> {
    geometry: Geometry<'v>,
    key: NodeKey,
    fold: bool,
    /// The node's chain, read the first time a chunk asks.
    chain: NodeChain,
    /// The effect the last chunk sat under and the chain into its inside;
    /// `None` inside when the effects above add no link to the node's chain.
    /// The effects above a chunk are its parent's, whatever the chunk.
    under: Option<(EntryIndex, Option<Folded>)>,
    scratch: Links<'v>,
    /// Chains to the surface read so far: the node's, and that of each child
    /// read through its own.
    chains: u64,
}

impl ContentLanding<'_> {
    /// The node whose entries it lands.
    pub(crate) fn node(&self) -> NodeKey {
        self.key
    }

    /// How many chains to the surface it read so far.
    pub(crate) fn chains(&self) -> u64 {
        self.chains
    }

    /// Where `entry` of the node's content and its scope land on the
    /// surface: what [`Geometry::entry_reach`] answers for it.
    pub(crate) fn entry_reach(&mut self, entry: EntryIndex) -> Reach {
        let geometry = self.geometry;
        let key = self.key;
        let (chunk, parent) = match geometry.record(key).content().entries().get(entry.get()) {
            Some(Entry::Chunk { chunk, parent }) if self.fold => (chunk, *parent),
            _ => return geometry.entry_reach(key, entry),
        };
        self.space(entry, parent).map_or(Reach::Nothing, |space| {
            space.content_reach(geometry, chunk.scope())
        })
    }

    /// Where the subtree of `child`, a boundary a slot of the node's content
    /// names, lands on the surface: what [`Geometry::subtree_reach`] answers
    /// for it.
    pub(crate) fn child_reach(&mut self, child: NodeKey) -> Reach {
        let geometry = self.geometry;
        let content = geometry.record(self.key).content();
        let Some(slot) = content.slot_entry(child).filter(|_| self.fold) else {
            self.chains += 1;
            return geometry.subtree_reach(child);
        };
        self.space(slot, content.entries()[slot.get()].parent())
            .map_or(Reach::Nothing, |space| space.placed_reach(geometry, child))
    }

    /// The chain into the space that holds `entry`, which sits under
    /// `parent`; `None` when the node is not attached.
    fn space(&mut self, entry: EntryIndex, parent: Option<EntryIndex>) -> Option<&Folded> {
        let geometry = self.geometry;
        if matches!(self.chain, NodeChain::Unread) {
            self.chains += 1;
            self.chain =
                Folded::of(geometry, self.key).map_or(NodeChain::Unattached, NodeChain::Read);
        }
        let NodeChain::Read(chain) = &self.chain else {
            return None;
        };
        let Some(parent) = parent else {
            return Some(chain);
        };
        if self
            .under
            .as_ref()
            .is_none_or(|(under, _)| *under != parent)
        {
            self.under = Some((
                parent,
                chain.entry_chain(geometry, entry, &mut self.scratch),
            ));
        }
        match &self.under {
            Some((_, Some(inner))) => Some(inner),
            _ => Some(chain),
        }
    }
}

/// A landing's chain into its node.
#[expect(
    clippy::large_enum_variant,
    reason = "a landing lives on the stack for one content; boxing its chain would allocate once per damaged content"
)]
enum NodeChain {
    /// No chunk asked yet.
    Unread,
    /// The node is not attached: nothing it holds is drawn.
    Unattached,
    Read(Folded),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A matrix by the plane's linear part, `[xx, xy, yx, yy]` by column.
    fn plane([a, b, c, d]: [f64; 4]) -> Matrix4 {
        let mut matrix = Matrix4::translation(30.0, -4.0, 2.0);
        for (entry, cell) in [(0, a), (1, b), (4, c), (5, d)] {
            matrix.m[entry] = cell;
        }
        matrix
    }

    #[test]
    fn a_map_is_read_by_its_plane_part() {
        // (the plane part, how far a pixel reaches across x and down y, whether
        // it keeps a rect's sides)
        for (cells, pixel, sides) in [
            ([1.0, 0.0, 0.0, 1.0], Some((1.0, 1.0)), true),
            ([0.5, 0.0, 0.0, 2.0], Some((2.0, 0.5)), true),
            ([-4.0, 0.0, 0.0, 0.25], Some((0.25, 4.0)), true),
            ([0.0, 1.0, -1.0, 0.0], Some((1.0, 1.0)), true),
            // x goes to y four times as long, y to x half as long.
            ([0.0, 4.0, 0.5, 0.0], Some((0.25, 2.0)), true),
            ([0.6, 0.8, -0.8, 0.6], Some((1.4, 1.4)), false),
            // A shear mixes the other axis into one of them.
            ([1.0, 1.0, 0.0, 1.0], Some((1.0, 2.0)), false),
            ([1.0, 0.0, 1.0, 1.0], Some((2.0, 1.0)), false),
            // One cell of a quarter turn left standing keeps no side either.
            ([1.0, 1.0, 1.0, 0.0], Some((1.0, 2.0)), false),
            ([0.0, 1.0, 1.0, 1.0], Some((2.0, 1.0)), false),
            ([1.0, 1.0, 1.0, 1.0], None, false),
            // The product of two scales is past the largest `f64`.
            ([1e200, 0.0, 0.0, 1e200], None, true),
        ] {
            let matrix = plane(cells);
            let to = ToSurface::of(&matrix);
            let near = match (to.pixel(), pixel) {
                (Some((x, y)), Some((across, down))) => {
                    (x - across).abs() < 1e-12 && (y - down).abs() < 1e-12
                }
                (read, pixel) => read == pixel,
            };
            assert!(near, "{cells:?}: {:?}, not {pixel:?}", to.pixel());
            assert_eq!(
                (to.keeps_sides(), keeps_sides(&matrix)),
                (sides, sides),
                "{cells:?}"
            );
        }
        for entry in [3, 7, 15] {
            let mut matrix = plane([2.0, 0.0, 0.0, 2.0]);
            matrix.m[entry] = 0.5;
            let to = ToSurface::of(&matrix);
            assert_eq!(
                (to, to.pixel(), keeps_sides(&matrix)),
                (
                    ToSurface {
                        plane: None,
                        whole: true,
                    },
                    None,
                    false
                ),
                "entry {entry} divides by a w that is not 1"
            );
        }
        // The rounding of a cosine leans a pixel by less than it shows.
        let quarter = Matrix4::rotation_z(std::f64::consts::FRAC_PI_2);
        assert!(ToSurface::of(&quarter).keeps_sides() && !keeps_sides(&quarter));
        // A step inside a turn is read through it: a shear is a scale across the
        // sides of a rect turned by 45°.
        let turn = Matrix4::rotation_z(std::f64::consts::FRAC_PI_4);
        let sheared = ToSurface::SURFACE
            .inside(Some(Map::Matrix(Matrix4::scaling(10.0, 1.0, 1.0))))
            .inside(Some(Map::Matrix(turn)));
        let (x, y) = sheared.pixel().expect("a map of full rank");
        let reach = 1.1 * std::f64::consts::FRAC_1_SQRT_2;
        assert!(
            (x - reach).abs() < 1e-12 && (y - reach).abs() < 1e-12,
            "{x} across and {y} down, not {reach}"
        );
    }

    #[test]
    fn a_part_is_replaced_in_a_union_only_where_another_part_holds_its_sides() {
        let rect =
            |left, top, right, bottom| Reach::Rect(Rect::from_ltrb(left, top, right, bottom));
        let whole = rect(0.0, 0.0, 100.0, 100.0);
        let inside = rect(10.0, 10.0, 90.0, 90.0);
        assert!(whole.can_replace(inside, Reach::Nothing));
        assert!(whole.can_replace(inside, rect(-5.0, -5.0, 200.0, 200.0)));
        // Each side held alone, and then drawn back from, or reached past.
        for (side, held, drew_back, reached) in [
            (
                "left",
                rect(0.0, 10.0, 90.0, 90.0),
                rect(1.0, 10.0, 90.0, 90.0),
                rect(-1.0, 10.0, 90.0, 90.0),
            ),
            (
                "top",
                rect(10.0, 0.0, 90.0, 90.0),
                rect(10.0, 1.0, 90.0, 90.0),
                rect(10.0, -1.0, 90.0, 90.0),
            ),
            (
                "right",
                rect(10.0, 10.0, 100.0, 90.0),
                rect(10.0, 10.0, 99.0, 90.0),
                rect(10.0, 10.0, 101.0, 90.0),
            ),
            (
                "bottom",
                rect(10.0, 10.0, 90.0, 100.0),
                rect(10.0, 10.0, 90.0, 99.0),
                rect(10.0, 10.0, 90.0, 101.0),
            ),
        ] {
            assert!(!whole.can_replace(held, drew_back), "{side}");
            assert!(!whole.can_replace(held, Reach::Nothing), "{side}");
            assert!(whole.can_replace(held, held), "{side}");
            assert!(whole.can_replace(held, reached), "{side}");
            assert!(whole.can_replace(held, Reach::Unbounded), "{side}");
        }
        assert!(whole.can_replace(Reach::Nothing, inside));
        assert!(Reach::Unbounded.can_replace(inside, Reach::Nothing));
        assert!(!Reach::Unbounded.can_replace(Reach::Unbounded, inside));
        assert!(Reach::Nothing.can_replace(Reach::Nothing, inside));
        for unread in [
            Reach::NonFinite.can_replace(inside, inside),
            whole.can_replace(Reach::NonFinite, inside),
            whole.can_replace(inside, Reach::NonFinite),
        ] {
            assert!(!unread, "a reach no chain could place has no sides");
        }
    }

    #[test]
    fn a_clip_spends_the_kernel_of_what_draws_in_it() {
        let clip = Rect::from_ltrb(0.0, 0.0, 50.0, 50.0);
        let mut links = Links::new();
        links.steps.push(Link::Clip(clip));
        for kernel in [0.25, 1.0, 8.0] {
            let drawn = Scope {
                local: Reach::Rect(Rect::from_ltrb(10.0, 10.0, 20.0, 20.0)),
                kernel,
                ..Scope::EMPTY
            };
            let through = drawn.through(&links, ToSurface::SURFACE);
            assert_eq!(
                (through.local, through.kernel),
                (Reach::Rect(clip), 0.0),
                "a kernel of {kernel}"
            );
            let empty = Scope {
                local: Reach::Nothing,
                kernel,
                ..Scope::EMPTY
            };
            assert_eq!(
                empty.through(&links, ToSurface::SURFACE).local,
                Reach::Nothing,
                "a kernel of {kernel} around nothing"
            );
        }
    }
}
