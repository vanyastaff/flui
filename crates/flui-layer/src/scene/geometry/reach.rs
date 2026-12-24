//! Where something lands in one space, and what a map, a clip and a filter make of it.

use flui_foundation::geometry::{Matrix4, Offset, Rect, cover};
use flui_painting::DamageExtent;
use flui_painting::paint::ImageFilter;

use super::to_surface::scales_alike;
use crate::damage::closure::{footprint, moved};
use crate::scene::content::Bounds;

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

    pub(super) fn rect(rect: Rect<f64>) -> Self {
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

/// `rect` moved by `offset`.
pub(super) fn translated(rect: Rect<f64>, offset: Offset) -> Reach {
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

/// `rect` mapped by `matrix`, covered by a rect.
pub(super) fn mapped(matrix: &Matrix4, rect: Rect<f64>) -> Reach {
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
pub(super) fn widened(matrix: &Matrix4, spread: f64) -> Option<f64> {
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
/// ([`Scope::spread`](super::scope::Scope::spread)), mapped by `matrix` and covered by a rect. The
/// mapped rect holds of a blur what the map makes of `spread` along each axis: where it scales them
/// apart, the rect grows by the rest of what the blur reaches there ([`widened`]).
pub(super) fn blurred(matrix: &Matrix4, rect: Rect<f64>, spread: f64) -> Reach {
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

/// `rect` grown by `x` and `y` on both sides of each axis.
pub(super) fn outset(rect: Rect<f64>, (x, y): (f64, f64)) -> Rect<f64> {
    Rect::from_ltrb(
        rect.min.x - x,
        rect.min.y - y,
        rect.max.x + x,
        rect.max.y + y,
    )
}

/// The whole device pixels a clip mapped to the surface touches, an
/// over-report for a hard clip, which snaps. The
/// renderer multiplies a pixel's coverage by an anti-aliased clip's, so content in a
/// pixel the clip's edge covers in part shows there even where its exact
/// geometry misses the clip.
pub(super) fn pixels_of(clip: Reach) -> Reach {
    match clip {
        Reach::Rect(rect) => Reach::rect(cover(rect)),
        other => other,
    }
}

/// `out` cut by `clip`, both in one space.
pub(super) fn clipped(out: Reach, clip: Reach) -> Reach {
    match (out, clip) {
        (Reach::Rect(inside), Reach::Rect(clip)) => {
            inside.intersect(&clip).map_or(Reach::Nothing, Reach::rect)
        }
        (Reach::Unbounded, clip @ (Reach::Rect(_) | Reach::Nothing)) => clip,
        (Reach::Rect(_), Reach::Nothing) => Reach::Nothing,
        (out, _) => out,
    }
}

/// Two clips that cut `out` one after another, as one.
pub(super) fn meet(outer: Reach, inner: Reach) -> Reach {
    match (outer, inner) {
        (Reach::Rect(a), Reach::Rect(b)) => a.intersect(&b).map_or(Reach::Nothing, Reach::rect),
        (Reach::Nothing, _) | (_, Reach::Nothing) => Reach::Nothing,
        (Reach::Unbounded | Reach::NonFinite, clip)
        | (clip, Reach::Unbounded | Reach::NonFinite) => clip,
    }
}

/// How a filter on a chain grows what it takes.
#[derive(Clone, Copy)]
pub(super) enum Spread {
    /// By its reach under the chain's map: the chain ends on the surface.
    Reach,
    /// Not at all: a kernel carries it.
    Kernel,
}

/// What `filter`, under `ctm`, makes of `out`: moved, and spread by its
/// reach when `spread` says so.
pub(super) fn filtered(filter: &ImageFilter, out: Reach, ctm: &Matrix4, spread: Spread) -> Reach {
    match out {
        Reach::Rect(input) => match spread {
            Spread::Reach => footprint(filter, input, ctm),
            Spread::Kernel => moved(filter, input, ctm),
        }
        .map_or(Reach::Unbounded, Reach::rect),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
