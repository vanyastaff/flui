//! What a scope draws and how it crosses the steps around it, with the reach of its
//! filters and the pixels that a box in a local space cannot hold.

use flui_foundation::geometry::Rect;
use flui_painting::paint::ImageFilter;
use smallvec::SmallVec;

use super::links::{Link, Links, Map, Moment, layer_links};
use super::reach::{Reach, clipped, outset, translated};
use super::to_surface::{ToSurface, keeps_sides};
use crate::damage::closure::moved;
use crate::damage::sweep::Sweep;
use crate::layer::Layer;
use crate::scene::version::NodeRecord;

/// What a scope draws, in the space that holds it, and how far that reaches past
/// it on the surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Scope {
    /// Everything drawn, with how far the blurs of its shadows and masks reach, which a map carries
    /// as it does the rest (ADR-0545 §3).
    pub(crate) local: Reach,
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
        kernel: 0.0,
        turned: 0.0,
    };

    /// What can land anywhere the clips around it allow.
    pub(crate) const ANYWHERE: Self = Self {
        local: Reach::Unbounded,
        ..Self::EMPTY
    };

    /// What is drawn there alone, spread by no filter.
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

    /// Both scopes, side by side: the union of what they draw, and the larger kernel and
    /// distance of a turned pixel of the two.
    pub(crate) fn join(self, other: Self) -> Self {
        Self {
            local: self.local.union(other.local),
            kernel: self.kernel.max(other.kernel),
            turned: self.turned.max(other.turned),
        }
    }

    /// Whether `self`, the join of `before` and of scopes not read here, becomes the join of
    /// those and `after` by joining `after` alone ([`Reach::can_replace`]): how far a
    /// turned pixel stands is held as each side is, by another scope or by `after`.
    pub(crate) fn can_replace(self, before: Self, after: Self) -> bool {
        let held = |whole: f64, before: f64, after: f64| before < whole || after >= before;
        self.local.can_replace(before.local, after.local)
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
    /// kernel there.
    pub(crate) fn through_by_side(self, links: &Links<'_>) -> Option<Self> {
        links.steps().iter().rev().try_fold(self, |scope, link| {
            let by_side = match *link {
                Link::Translate(_)
                | Link::Swept(Sweep::Offsets(_) | Sweep::Toward(_))
                | Link::Extent(_)
                | Link::Everywhere
                | Link::Popup(_)
                | Link::Hidden => true,
                Link::Matrix(..) | Link::Resolved(_) | Link::Carried(_) | Link::Swung(_) => {
                    match links.map(link) {
                        Some(Map::Matrix(matrix)) => keeps_sides(&matrix),
                        Some(Map::Translate(_)) | None => true,
                    }
                }
                Link::Clip(clip, _) => clipped(scope.local, Reach::rect(clip)) != Reach::Nothing,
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
    /// the surface. In a bound that is stored the pixels a turned one stands beside the box
    /// cross it on, since whether siblings hold them is read from
    /// their union, whatever clips stand above them ([`Self::through_by_side`]).
    #[inline]
    fn crossing<'v>(self, link: &Link<'v>, links: &Links<'v>, to: ToSurface) -> Self {
        match *link {
            Link::Translate(_)
            | Link::Matrix(..)
            | Link::Resolved(_)
            | Link::Carried(_)
            | Link::Swung(_) => {
                let map = links.map(link);
                let local = match (self.local, map) {
                    (Reach::Rect(rect), Some(map)) => map.rect(rect),
                    (other, _) => other,
                };
                // Whatever the scope draws: what siblings draw is mapped then as their union is.
                let turned = match map {
                    Some(Map::Matrix(matrix)) => ToSurface::of(&matrix).turned(self.turned),
                    Some(Map::Translate(_)) | None => self.turned,
                };
                Self {
                    local,
                    kernel: self.kernel + link.carried(),
                    turned,
                }
            }
            Link::Popup(_) | Link::Hidden => Self::EMPTY,
            Link::Swept(sweep) => Self {
                local: self.local.swept(sweep),
                kernel: self.kernel + sweep.loose(),
                turned: sweep.turned(self.turned),
            },
            Link::Clip(clip, _) if self.kernel > 0.0 && self.local != Reach::Nothing => Self {
                local: Reach::rect(clip),
                kernel: 0.0,
                turned: if to.whole { 0.0 } else { self.turned },
            },
            Link::Clip(clip, _) => cut_by(clip, self, to),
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
    /// magnifier scales the kernel and the distance of a turned pixel. What a
    /// filter no length bounds draws has no bound but the nearest clip outside it, and so has what
    /// magnifiers past an `f64` make of either.
    pub(super) fn filtered(self, filter: &ImageFilter) -> Self {
        let bounded = filter.local_reach().and_then(|reach| {
            let kernel = self.kernel * reach.magnification() + reach.pixels();
            let turned = self.turned * reach.magnification();
            let local = match self.local {
                Reach::Rect(rect) => {
                    let [x, y] = reach.lengths();
                    Reach::rect(outset(moved(filter, rect)?, (x, y)))
                }
                other => other,
            };
            [kernel, turned]
                .iter()
                .all(|reach| reach.is_finite())
                .then_some(Self {
                    local,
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
/// Under a chain that is known, content that no pixel spans from to the clip is cut away. A chain
/// that bounds no distance, and a sweep that turns the clip, keep it whole.
fn cut_by(clip: Rect<f64>, content: Scope, to: ToSurface) -> Scope {
    let clip = Reach::rect(clip);
    let (Reach::Rect(ink), Reach::Rect(open)) = (content.local, clip) else {
        let spent = to.whole && content.local == Reach::Unbounded;
        return Scope {
            local: clipped(content.local, clip),
            turned: if spent { 0.0 } else { content.turned },
            ..content
        };
    };
    if open.contains_rect(&ink) {
        return content;
    }
    let cut = |local| Scope { local, ..content };
    let shown = Reach::rect(ink.shown_through(&open));
    if !to.whole {
        return cut(if to.bounds_distance() { shown } else { clip });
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
    use super::super::links::ClipEdges;
    use super::*;

    #[test]
    fn a_clip_spends_the_kernel_of_what_draws_in_it() {
        let clip = Rect::from_ltrb(0.0, 0.0, 50.0, 50.0);
        let mut links = Links::new();
        links.push(Link::Clip(clip, ClipEdges::Fitted));
        for kernel in [0.25, 1.0, 8.0] {
            let drawn = Scope {
                local: Reach::Rect(Rect::from_ltrb(10.0, 10.0, 20.0, 20.0)),
                kernel,
                turned: 0.5,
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
        links.push(Link::Clip(clip, ClipEdges::Fitted));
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
