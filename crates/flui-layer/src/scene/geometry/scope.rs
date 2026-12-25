//! What a scope draws and how it crosses the steps around it, with the reach of its blurs and
//! filters that a box in a local space cannot hold.

use flui_foundation::geometry::Rect;
use flui_painting::paint::ImageFilter;
use smallvec::SmallVec;

use super::links::{Link, Links, Map, Moment, layer_links};
use super::reach::{Reach, blurred, clipped, outset, translated, widened};
use super::to_surface::{ToSurface, keeps_sides, scales_alike};
use crate::damage::closure::moved;
use crate::damage::sweep::Sweep;
use crate::layer::Layer;
use crate::scene::version::NodeRecord;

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
    /// The device pixels its filters and moving translations add to it once it is mapped to the
    /// surface. What a filter reaches past them is in `local`, as lengths of its space are.
    pub(crate) kernel: f64,
    /// The device pixels at which one that shows what a clip left can stand beside `local`, where
    /// a map under this space turned the two ([`ToSurface::turned`]). A map further out that
    /// stretches one direction more than another takes it farther, and none makes less of it.
    pub(crate) turned: f64,
}

/// Every node, effect and block of siblings holds one, in the size of a cache line.
const _: () = assert!(size_of::<Scope>() <= 64);

impl Scope {
    pub(crate) const EMPTY: Self = Self {
        local: Reach::Nothing,
        spread: 0.0,
        kernel: 0.0,
        turned: 0.0,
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
        layer_links(layer, None, None, Moment::Any, &mut links);
        Some(self.through(&links, ToSurface::STORED))
    }

    /// Both scopes, side by side: the union of what they draw, and the larger blur, kernel and
    /// distance of a turned pixel of the two.
    pub(crate) fn join(self, other: Self) -> Self {
        Self {
            local: self.local.union(other.local),
            spread: self.spread.max(other.spread),
            kernel: self.kernel.max(other.kernel),
            turned: self.turned.max(other.turned),
        }
    }

    /// Whether `self`, the join of `before` and of scopes not read here, becomes the join of
    /// those and `after` by joining `after` alone ([`Reach::can_replace`]): how far a blur
    /// reaches and a turned pixel stands is held as each side is, by another scope or by `after`.
    pub(crate) fn can_replace(self, before: Self, after: Self) -> bool {
        let held = |whole: f64, before: f64, after: f64| before < whole || after >= before;
        self.local.can_replace(before.local, after.local)
            && held(self.spread, before.spread, after.spread)
            && held(self.turned, before.turned, after.turned)
    }

    /// What the boundary `child` draws in the space that slots it, from its
    /// stored bounds.
    pub(super) fn slotted(child: &NodeRecord) -> Self {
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
        let mut outside: SmallVec<[ToSurface; 16]> = SmallVec::with_capacity(links.steps().len());
        let mut to = outer;
        for link in links.steps() {
            outside.push(to);
            to = to.within(link, links);
        }
        links
            .steps()
            .iter()
            .zip(outside)
            .rev()
            .fold(self, |scope, (link, to)| scope.crossing(link, links, to))
    }

    /// The scope as [`Self::through`] answers it, where each of its four
    /// sides crosses every step of `links` on its own: a move, a sweep, a scale, an
    /// exact quarter turn (`keeps_sides`), a cut and an extent each take a side
    /// to a side whatever the other three are, and keep the outermost of
    /// several the outermost.
    /// So the outermost of what siblings draw there is what the union of
    /// them draws, read a sibling at a time.
    ///
    /// `None` where a step mixes them: another turn in the plane, a track's
    /// included, or a perspective, a filter, and a clip that shows nothing of a scope, whose
    /// siblings' union may still stretch across the clip and take the scope's
    /// kernel there. A blur off the clip is not one, since it keeps the clip whole.
    /// So do two steps where `beside`, the widest blur of the siblings, is any: a
    /// scale of the axes apart, which grows their union by that blur, and a clip
    /// that cuts a scope with no blur of its own, which it keeps whole for a blurred
    /// union.
    pub(crate) fn through_by_side(self, links: &Links<'_>, beside: f64) -> Option<Self> {
        links.steps().iter().rev().try_fold(self, |scope, link| {
            let by_side = match *link {
                Link::Translate(_)
                | Link::Swept(Sweep::Offsets(_) | Sweep::Toward(_))
                | Link::Extent(_)
                | Link::Everywhere
                | Link::Popup(_)
                | Link::Hidden => true,
                Link::Matrix(..) | Link::Resolved(_) | Link::Carried(_) => match links.map(link) {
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
                // The farthest corner of a turn is of no one side.
                Link::Swept(Sweep::Around { .. }) | Link::Filter(..) => false,
            };
            // No clip here cuts a scope away whole, and no map turns it, so nothing
            // kept of one reads the map to the surface.
            by_side.then(|| scope.crossing(link, links, ToSurface::STORED))
        })
    }

    /// The scope one step further out, across `link` of `links`. A filter
    /// moves and grows what it takes ([`Self::filtered`]), and a moving
    /// translation adds the pixel it carries to the kernel
    /// (ADR-0425 §3); a clip over a scope with a kernel bounds it by the
    /// clip, its kernel spent, since a local bound cannot hold device pixels
    /// but the clip still bounds all they draw. A clip keeps what a pixel of the
    /// surface shows of the scope in it (`cut_by`), a pixel its anti-aliased edge
    /// shares with the scope included, by `to`, the map from outside the step to
    /// the surface. In a bound that is stored a blur crosses it on, and so do the pixels a
    /// turned one stands beside the box, since whether siblings hold either is read from
    /// their union, whatever clips stand above them ([`Self::through_by_side`]); under a chain
    /// that is known the cut spends the blur.
    #[inline]
    fn crossing<'v>(self, link: &Link<'v>, links: &Links<'v>, to: ToSurface) -> Self {
        match *link {
            Link::Translate(_) | Link::Matrix(..) | Link::Resolved(_) | Link::Carried(_) => {
                let map = links.map(link);
                let local = match (self.local, map) {
                    (Reach::Rect(rect), Some(Map::Matrix(matrix))) => {
                        blurred(&matrix, rect, self.spread)
                    }
                    (Reach::Rect(rect), Some(map @ Map::Translate(_))) => map.rect(rect),
                    (other, _) => other,
                };
                // Whatever the scope draws: what siblings draw is mapped then as their union is.
                let (spread, turned) = match map {
                    Some(Map::Matrix(matrix)) => (
                        widened(&matrix, self.spread).unwrap_or(0.0),
                        ToSurface::of(&matrix).turned(self.turned),
                    ),
                    Some(Map::Translate(_)) | None => (self.spread, self.turned),
                };
                Self {
                    local,
                    spread,
                    kernel: self.kernel + link.carried(),
                    turned,
                }
            }
            Link::Popup(_) | Link::Hidden => Self::EMPTY,
            Link::Swept(sweep) => Self {
                local: self.local.swept(sweep),
                kernel: self.kernel + sweep.loose(),
                turned: sweep.turned(self.turned),
                ..self
            },
            Link::Clip(clip) if self.kernel > 0.0 && self.local != Reach::Nothing => Self {
                local: Reach::rect(clip),
                kernel: 0.0,
                spread: if to.whole { 0.0 } else { self.spread },
                turned: if to.whole { 0.0 } else { self.turned },
            },
            Link::Clip(clip) => cut_by(clip, self, to),
            Link::Filter(filter, _) => self.filtered(filter),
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

    /// What `filter` draws of the scope, in the space the filter is in: moved by its
    /// transforms, and grown by its reach there ([`ImageFilter::local_reach`]), which any map
    /// further out scales with the rest. Only the device pixels of it join the kernel, and a
    /// magnifier scales the kernel, the distance of a turned pixel and the blurs it takes. What a
    /// filter no length bounds draws has no bound but the nearest clip outside it, and so has what
    /// magnifiers past an `f64` make of a blur.
    pub(super) fn filtered(self, filter: &ImageFilter) -> Self {
        let bounded = filter.local_reach().and_then(|reach| {
            let spread = self.spread * reach.magnification();
            let kernel = self.kernel * reach.magnification() + reach.pixels();
            let turned = self.turned * reach.magnification();
            let local = match self.local {
                Reach::Rect(rect) => {
                    let [x, y] = reach.lengths();
                    Reach::rect(outset(moved(filter, rect)?, (x, y)))
                }
                other => other,
            };
            [spread, kernel, turned]
                .iter()
                .all(|reach| reach.is_finite())
                .then_some(Self {
                    local,
                    spread,
                    kernel,
                    turned,
                })
        });
        bounded.unwrap_or(Self::drawn(match self.local {
            Reach::Rect(_) => Reach::Unbounded,
            other => other,
        }))
    }
}

/// What of `clip` a pixel shows with some of `content` in it, both in one
/// space, whose map to the surface is `to` ([`Scope::crossing`]).
///
/// A pixel under any map that keeps the sides of a rect upright touches what the two share, or the
/// edge of the clip between them, whatever its size ([`Rect::shown_through`]). One under a map that
/// turns them meets that on each axis alone, and stands beside it by pixels of its own, which the
/// map adds as the scope crosses it ([`Scope::turned`]).
///
/// The maps above a bound that is stored are not known. A clip that cuts a blur is kept whole
/// there: how far that reaches is told on the surface, and neither what the clip and
/// the box share nor a strip of the clip says what a map that turns and scales the
/// axes apart brings of it into the clip.
///
/// Under a chain that is known the box is grown to all the blur reaches before it is
/// cut ([`ToSurface::blur`]), and the blur is spent there, as a kernel is at a clip:
/// no map further out adds what the clip took away. Content that no pixel spans from to the clip
/// is cut away. A chain that bounds no distance, and a sweep that turns the clip, keep it whole.
fn cut_by(clip: Rect<f64>, content: Scope, to: ToSurface) -> Scope {
    let clip = Reach::rect(clip);
    let (Reach::Rect(ink), Reach::Rect(open)) = (content.local, clip) else {
        let spent = to.whole && content.local == Reach::Unbounded;
        return Scope {
            local: clipped(content.local, clip),
            spread: if spent { 0.0 } else { content.spread },
            turned: if spent { 0.0 } else { content.turned },
            ..content
        };
    };
    let cut = |local| Scope {
        local,
        spread: if to.whole { 0.0 } else { content.spread },
        ..content
    };
    let ink = if to.whole {
        let Some(blur) = to.blur(content.spread) else {
            return cut(clip);
        };
        outset(ink, blur)
    } else {
        ink
    };
    if open.contains_rect(&ink) {
        return content;
    }
    let shown = Reach::rect(ink.shown_through(&open));
    if !to.whole {
        let sharp = content.spread == 0.0;
        return cut(if sharp && to.bounds_distance() {
            shown
        } else {
            clip
        });
    }
    let Some((x, y)) = to.pixel() else {
        return cut(clip);
    };
    let off = content.turned * x.max(y);
    let near = Reach::rect(outset(ink, (x + off, y + off)));
    cut(match clipped(near, clip) {
        Reach::Nothing => Reach::Nothing,
        _ => shown,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_spends_the_kernel_of_what_draws_in_it() {
        let clip = Rect::from_ltrb(0.0, 0.0, 50.0, 50.0);
        let mut links = Links::new();
        links.push(Link::Clip(clip));
        for kernel in [0.25, 1.0, 8.0] {
            let drawn = Scope {
                local: Reach::Rect(Rect::from_ltrb(10.0, 10.0, 20.0, 20.0)),
                kernel,
                turned: 0.5,
                ..Scope::EMPTY
            };
            let through = drawn.through(&links, ToSurface::SURFACE);
            assert_eq!(
                (through.local, through.kernel, through.turned),
                (Reach::Rect(clip), 0.0, 0.0),
                "a kernel of {kernel}"
            );
            let empty = Scope {
                local: Reach::Nothing,
                kernel,
                turned: 0.5,
                ..Scope::EMPTY
            };
            assert_eq!(
                empty.through(&links, ToSurface::SURFACE).local,
                Reach::Nothing,
                "a kernel of {kernel} around nothing"
            );
        }
    }

    /// Under a chain that is known, content no pixel spans to from the clip is cut away: a pixel
    /// further than its own width, and what a turned one stands beside the box, says none does.
    #[test]
    fn a_known_chain_cuts_away_what_no_pixel_spans_to() {
        let clip = Rect::from_ltrb(0.0, 0.0, 50.0, 50.0);
        let mut links = Links::new();
        links.push(Link::Clip(clip));
        let strip = Reach::Rect(Rect::from_ltrb(49.0, 10.0, 50.0, 20.0));
        for (apart, turned, kept) in [
            (0.75, 0.0, strip),
            (1.25, 0.0, Reach::Nothing),
            (1.25, 0.5, strip),
            (1.75, 0.5, Reach::Nothing),
        ] {
            let drawn = Scope {
                local: Reach::Rect(Rect::from_ltrb(50.0 + apart, 10.0, 70.0, 20.0)),
                turned,
                ..Scope::EMPTY
            };
            for (outer, kept) in [(ToSurface::SURFACE, kept), (ToSurface::STORED, strip)] {
                assert_eq!(
                    drawn.through(&links, outer).local,
                    kept,
                    "{apart} apart, {turned} beside, {outer:?}"
                );
            }
        }
    }
}
