//! The two whole-pixel spaces replay works in, and the one way between them.
//!
//! Recording keeps a scissor in *root pixels*: device pixels of the root
//! target, signed, since an offscreen attachment and a filter's halo reach
//! left of and above the root's pixel (0, 0). A pass draws into one
//! *attachment*, addressed in its own *texels* from (0, 0), and a wgpu
//! scissor takes nothing else. An [`AttachmentOrigin`] is the bridge: the
//! root pixel an attachment's texel (0, 0) covers.
//!
//! No function but [`RootRect::in_attachment`] takes a [`RootRect`] to a
//! [`TexelRect`]: it moves the rect by the origin and clamps it to the
//! attachment. Only this module writes a [`TexelRect`]'s fields, so one
//! always holds a texel, and a pass takes its scissor as one: a recorded rect
//! handed to a pass does not compile and an empty scissor does not exist.
//! Code that computes a crop in texels of its own builds the rect with
//! [`TexelRect::try_new`], and answers itself for the crop lying inside its
//! attachment.
//!
//! Root is the target a segment replays into. A segment replayed into an
//! offscreen attachment of its own has that attachment as its root, at
//! [`AttachmentOrigin::ROOT`].

use flui_foundation::geometry::Rect;

/// A rect of whole root pixels: signed position, unsigned size. Any four
/// values are a rect, one of no pixels included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RootRect {
    pub(crate) x: i64,
    pub(crate) y: i64,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl RootRect {
    pub(crate) const fn new(x: i64, y: i64, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// The smallest rect of whole pixels that holds `rect`; `None` for one that is not finite.
    pub(crate) fn covering(rect: Rect<f64>) -> Option<Self> {
        if !rect.is_finite() {
            return None;
        }
        // The casts saturate, and so does the extent past what a `u32` holds.
        let (x, y) = (rect.left().floor() as i64, rect.top().floor() as i64);
        Some(Self {
            x,
            y,
            width: extent(x, rect.right().ceil() as i64),
            height: extent(y, rect.bottom().ceil() as i64),
        })
    }

    /// Its bounds as a rect of root device pixels.
    pub(crate) fn bounds(self) -> Rect<f64> {
        Rect::from_xywh(
            self.x as f64,
            self.y as f64,
            f64::from(self.width),
            f64::from(self.height),
        )
    }

    /// One past its last column; saturates instead of wrapping.
    pub(crate) const fn right(self) -> i64 {
        self.x.saturating_add(self.width as i64)
    }

    /// Whether it holds no pixel.
    pub(crate) const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    /// One past its last row; saturates instead of wrapping.
    pub(crate) const fn bottom(self) -> i64 {
        self.y.saturating_add(self.height as i64)
    }

    /// The pixels both rects hold. A rect of no pixels when they share none:
    /// a scissor that admits nothing is still a scissor, not "no clip".
    pub(crate) fn intersection(self, other: Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        Self {
            x,
            y,
            width: extent(x, right),
            height: extent(y, bottom),
        }
    }

    /// The smallest rect that holds both.
    pub(crate) fn enclosing(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            width: extent(x, self.right().max(other.right())),
            height: extent(y, self.bottom().max(other.bottom())),
        }
    }

    /// It with `x` more columns on either side and `y` more rows above and below.
    pub(crate) fn grown(self, x: u32, y: u32) -> Self {
        let (left, top) = (
            self.x.saturating_sub(i64::from(x)),
            self.y.saturating_sub(i64::from(y)),
        );
        Self {
            x: left,
            y: top,
            width: extent(left, self.right().saturating_add(i64::from(x))),
            height: extent(top, self.bottom().saturating_add(i64::from(y))),
        }
    }

    /// This rect in the pixels of an attachment that holds `tile` alone at
    /// `scale` texels a pixel: cut to the tile, measured from the tile's
    /// corner and scaled. A rect of no pixels when the two share none.
    #[cfg(test)]
    pub(crate) fn scaled_into(self, tile: Self, scale: u32) -> Self {
        let cut = self.intersection(tile);
        if cut.is_empty() {
            return Self::new(0, 0, 0, 0);
        }
        // A cut that holds a pixel lies inside the tile, so its corner from
        // the tile's is below the tile's extent and scales within `i64`.
        Self::new(
            (cut.x - tile.x) * i64::from(scale),
            (cut.y - tile.y) * i64::from(scale),
            cut.width.saturating_mul(scale),
            cut.height.saturating_mul(scale),
        )
    }

    /// Whether a `width × height` quad at `(x, y)` shares no pixel with it.
    pub(crate) const fn misses(self, x: i64, y: i64, width: i64, height: i64) -> bool {
        x + width <= self.x || y + height <= self.y || x >= self.right() || y >= self.bottom()
    }

    /// Whether it holds every pixel of the `width × height` quad at `(x, y)`.
    pub(crate) fn holds(self, x: f64, y: f64, width: f64, height: f64) -> bool {
        // Whole pixels below 2^53 are exact in `f64`.
        let (left, top) = (self.x as f64, self.y as f64);
        x >= left
            && y >= top
            && x + width <= left + f64::from(self.width)
            && y + height <= top + f64::from(self.height)
    }

    /// Its texels in an attachment of `size` whose texel (0, 0) is root pixel
    /// `origin`, or `None` when none of it lands there: the caller skips its
    /// draw, since wgpu refuses an empty or out-of-bounds scissor.
    pub(crate) fn in_attachment(
        self,
        origin: AttachmentOrigin,
        size: (u32, u32),
    ) -> Option<TexelRect> {
        let (width, height) = (i64::from(size.0), i64::from(size.1));
        let x = self.x.saturating_sub(origin.x);
        let y = self.y.saturating_sub(origin.y);
        let left = x.clamp(0, width);
        let top = y.clamp(0, height);
        let right = x.saturating_add(i64::from(self.width)).clamp(0, width);
        let bottom = y.saturating_add(i64::from(self.height)).clamp(0, height);
        // Each edge lies in `0..=size`, so it fits `u32`.
        TexelRect::try_new(
            left as u32,
            top as u32,
            extent(left, right),
            extent(top, bottom),
        )
    }
}

/// `to - from` as an extent: zero when `to` is not past `from`, `u32::MAX`
/// when the distance is wider than an extent holds.
fn extent(from: i64, to: i64) -> u32 {
    u32::try_from(to.saturating_sub(from).max(0)).unwrap_or(u32::MAX)
}

/// The root pixel an attachment's texel (0, 0) covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct AttachmentOrigin {
    pub(crate) x: i64,
    pub(crate) y: i64,
}

impl AttachmentOrigin {
    /// The root target's own origin.
    pub(crate) const ROOT: Self = Self { x: 0, y: 0 };

    pub(crate) const fn new(x: i64, y: i64) -> Self {
        Self { x, y }
    }

    /// The origin of an attachment whose texel (0, 0) is texel `(dx, dy)` of
    /// the attachment at this origin.
    pub(crate) const fn offset(self, dx: i64, dy: i64) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
        }
    }
}

/// A rect of one attachment's texels: what a wgpu scissor takes. It holds at
/// least one texel and its far edges fit `u32`; that it lies inside the
/// attachment is its builder's to hold, as [`RootRect::in_attachment`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TexelRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl TexelRect {
    /// `None` for a rect of no texels, and for one whose far edge passes
    /// `u32`, which no attachment holds.
    pub(crate) const fn try_new(x: u32, y: u32, width: u32, height: u32) -> Option<Self> {
        if width == 0
            || height == 0
            || x.checked_add(width).is_none()
            || y.checked_add(height).is_none()
        {
            None
        } else {
            Some(Self {
                x,
                y,
                width,
                height,
            })
        }
    }

    /// Every texel of an attachment of `size`; `None` for an attachment of
    /// no texels.
    pub(crate) const fn whole(size: (u32, u32)) -> Option<Self> {
        Self::try_new(0, 0, size.0, size.1)
    }

    /// This rect as an attachment that holds `region` alone addresses it:
    /// from `region`'s first texel. `region` starts at or before this rect
    /// on both axes.
    pub(crate) const fn addressed_from(self, region: Self) -> Self {
        Self {
            x: self.x - region.x,
            y: self.y - region.y,
            width: self.width,
            height: self.height,
        }
    }

    /// Its first column.
    pub(crate) const fn x(self) -> u32 {
        self.x
    }

    /// Its first row.
    pub(crate) const fn y(self) -> u32 {
        self.y
    }

    /// Its columns, at least one.
    pub(crate) const fn width(self) -> u32 {
        self.width
    }

    /// Its rows, at least one.
    pub(crate) const fn height(self) -> u32 {
        self.height
    }

    /// One past its last column, which `try_new` holds within `u32`.
    pub(crate) const fn right(self) -> u32 {
        self.x + self.width
    }

    /// One past its last row.
    pub(crate) const fn bottom(self) -> u32 {
        self.y + self.height
    }
}

#[cfg(test)]
mod tests {
    use super::{AttachmentOrigin, RootRect, TexelRect};

    const SIZE: (u32, u32) = (100, 50);

    fn texels(x: u32, y: u32, width: u32, height: u32) -> Option<TexelRect> {
        TexelRect::try_new(x, y, width, height)
    }

    #[test]
    fn a_root_rect_is_moved_by_the_origin_and_clamped_to_the_attachment() {
        let at = AttachmentOrigin::new;
        // (rect, origin, texels)
        let rows = [
            // Inside, at the root's origin: unchanged.
            (
                RootRect::new(10, 5, 20, 10),
                at(0, 0),
                texels(10, 5, 20, 10),
            ),
            // The origin moves it: root pixel (30, 20) is texel (0, 0).
            (
                RootRect::new(40, 25, 20, 10),
                at(30, 20),
                texels(10, 5, 20, 10),
            ),
            // A negative origin: the attachment starts left of and above the root.
            (
                RootRect::new(-8, -4, 20, 10),
                at(-10, -5),
                texels(2, 1, 20, 10),
            ),
            // Cut by the left and top edges.
            (RootRect::new(-5, -5, 20, 10), at(0, 0), texels(0, 0, 15, 5)),
            // Cut by the right and bottom edges.
            (
                RootRect::new(90, 45, 20, 10),
                at(0, 0),
                texels(90, 45, 10, 5),
            ),
            // Wider than the attachment on every side.
            (
                RootRect::new(-1000, -1000, 5000, 5000),
                at(0, 0),
                texels(0, 0, 100, 50),
            ),
            // Wholly left of, above, right of and below it: no texel.
            (RootRect::new(-30, 5, 20, 10), at(0, 0), None),
            (RootRect::new(10, -30, 20, 10), at(0, 0), None),
            (RootRect::new(100, 5, 20, 10), at(0, 0), None),
            (RootRect::new(10, 50, 20, 10), at(0, 0), None),
            // Touching an edge from outside shares no texel with it.
            (RootRect::new(-20, 5, 20, 10), at(0, 0), None),
            // A rect of no pixels.
            (RootRect::new(10, 5, 0, 10), at(0, 0), None),
            (RootRect::new(10, 5, 20, 0), at(0, 0), None),
            // Positions and extents at the ends of their types neither wrap nor panic.
            (
                RootRect::new(i64::MIN, i64::MIN, u32::MAX, u32::MAX),
                at(i64::MAX, i64::MAX),
                None,
            ),
            (
                RootRect::new(i64::MAX, i64::MAX, u32::MAX, u32::MAX),
                at(i64::MIN, i64::MIN),
                None,
            ),
            (
                RootRect::new(i64::MIN, i64::MIN, u32::MAX, u32::MAX),
                at(i64::MIN, i64::MIN),
                texels(0, 0, 100, 50),
            ),
        ];
        for (rect, origin, expected) in rows {
            assert_eq!(
                rect.in_attachment(origin, SIZE),
                expected,
                "{rect:?} in an attachment at {origin:?}"
            );
        }
        assert_eq!(
            RootRect::new(0, 0, 10, 10).in_attachment(AttachmentOrigin::ROOT, (0, 50)),
            None,
            "an attachment of no texels holds none"
        );
    }

    #[test]
    fn a_texel_rect_holds_a_texel_and_ends_within_u32() {
        assert_eq!(TexelRect::try_new(3, 4, 0, 5), None);
        assert_eq!(TexelRect::try_new(3, 4, 5, 0), None);
        assert_eq!(TexelRect::try_new(u32::MAX, 0, 1, 1), None);
        assert_eq!(TexelRect::try_new(0, u32::MAX - 1, 1, 2), None);
        let last = TexelRect::try_new(u32::MAX - 1, u32::MAX - 2, 1, 2).expect("texels");
        assert_eq!((last.right(), last.bottom()), (u32::MAX, u32::MAX));
    }

    #[test]
    fn the_whole_of_an_attachment_is_every_texel_or_none() {
        assert_eq!(TexelRect::whole(SIZE), texels(0, 0, 100, 50));
        assert_eq!(TexelRect::whole((0, 50)), None);
        assert_eq!(TexelRect::whole((100, 0)), None);
        let whole = TexelRect::whole(SIZE).expect("an attachment of texels");
        assert_eq!((whole.right(), whole.bottom()), (100, 50));
    }

    #[test]
    fn an_intersection_is_the_shared_pixels_and_stays_a_rect_when_empty() {
        let a = RootRect::new(-10, -10, 30, 30);
        // (other, shared)
        let rows = [
            (RootRect::new(0, 0, 100, 100), RootRect::new(0, 0, 20, 20)),
            (
                RootRect::new(-50, -50, 45, 45),
                RootRect::new(-10, -10, 5, 5),
            ),
            (a, a),
            // Disjoint: no pixels, at the later of the two starts.
            (RootRect::new(40, 0, 10, 10), RootRect::new(40, 0, 0, 10)),
            (RootRect::new(0, 40, 10, 10), RootRect::new(0, 40, 10, 0)),
            // An extent that would pass `i64::MAX` saturates.
            (
                RootRect::new(i64::MAX - 5, 0, u32::MAX, 10),
                RootRect::new(i64::MAX - 5, 0, 0, 10),
            ),
        ];
        for (other, shared) in rows {
            assert_eq!(a.intersection(other), shared, "{a:?} with {other:?}");
            assert_eq!(other.intersection(a), shared, "{other:?} with {a:?}");
        }
    }

    #[test]
    fn a_rect_scaled_into_a_tile_is_cut_to_it_and_measured_from_its_corner() {
        let tile = RootRect::new(-20, 10, 40, 30);
        // (rect, scaled)
        let rows = [
            // Inside the tile.
            (RootRect::new(-15, 14, 10, 6), RootRect::new(10, 8, 20, 12)),
            // The tile itself: the whole attachment.
            (tile, RootRect::new(0, 0, 80, 60)),
            // Cut by the tile's left and top edges.
            (RootRect::new(-30, 0, 25, 16), RootRect::new(0, 0, 30, 12)),
            // Cut by its right and bottom edges.
            (RootRect::new(10, 35, 50, 50), RootRect::new(60, 50, 20, 10)),
            // Outside the tile, and at the ends of the types: no pixels.
            (RootRect::new(20, 10, 5, 5), RootRect::new(0, 0, 0, 0)),
            (
                RootRect::new(i64::MAX - 1, i64::MAX - 1, u32::MAX, u32::MAX),
                RootRect::new(0, 0, 0, 0),
            ),
            (
                RootRect::new(i64::MIN, i64::MIN, 1, 1),
                RootRect::new(0, 0, 0, 0),
            ),
        ];
        for (rect, scaled) in rows {
            assert_eq!(rect.scaled_into(tile, 2), scaled, "{rect:?} into {tile:?}");
        }
        assert_eq!(
            RootRect::new(-15, 14, 10, 6).scaled_into(tile, 1),
            RootRect::new(5, 4, 10, 6)
        );
    }

    #[test]
    fn a_quad_misses_a_rect_it_shares_no_pixel_with() {
        let rect = RootRect::new(10, 20, 30, 40);
        // (x, y, width, height, misses)
        let rows = [
            (10, 20, 30, 40, false),
            (39, 59, 1, 1, false),
            (0, 0, 11, 21, false),
            // Touching each edge from outside.
            (0, 20, 10, 40, true),
            (10, 0, 30, 20, true),
            (40, 20, 5, 40, true),
            (10, 60, 30, 5, true),
        ];
        for (x, y, width, height, misses) in rows {
            assert_eq!(
                rect.misses(x, y, width, height),
                misses,
                "a {width}x{height} quad at ({x}, {y})"
            );
        }
    }

    #[test]
    fn a_rect_holds_a_quad_that_lies_inside_it() {
        let rect = RootRect::new(-10, -20, 30, 40);
        // (x, y, width, height, holds)
        let rows = [
            (-10.0, -20.0, 30.0, 40.0, true),
            (0.0, 0.0, 1.0, 1.0, true),
            (-11.0, -20.0, 30.0, 40.0, false),
            (-10.0, -21.0, 30.0, 40.0, false),
            (-10.0, -20.0, 31.0, 40.0, false),
            (-10.0, -20.0, 30.0, 41.0, false),
        ];
        for (x, y, width, height, holds) in rows {
            assert_eq!(
                rect.holds(x, y, width, height),
                holds,
                "a {width}x{height} quad at ({x}, {y})"
            );
        }
    }

    #[test]
    fn the_bounds_of_a_root_rect_are_its_pixels_as_a_float_rect() {
        // Neither square nor at the origin, so a swapped axis or extent shows.
        let bounds = RootRect::new(-7, 3, 20, 10).bounds();
        assert_eq!(
            (bounds.left(), bounds.top(), bounds.right(), bounds.bottom()),
            (-7.0, 3.0, 13.0, 13.0)
        );
    }

    #[test]
    fn a_root_rect_is_empty_when_either_extent_is_zero() {
        assert!(!RootRect::new(-7, 3, 1, 1).is_empty());
        assert!(RootRect::new(-7, 3, 0, 10).is_empty());
        assert!(RootRect::new(-7, 3, 20, 0).is_empty());
    }

    #[test]
    fn a_rect_addressed_from_a_region_keeps_its_size_and_moves_by_the_regions_corner() {
        let region = TexelRect::try_new(2, 6, 12, 8).expect("a region of texels");
        let scissor = TexelRect::try_new(3, 10, 9, 4).expect("a scissor of texels");
        assert_eq!(
            scissor.addressed_from(region),
            texels(1, 4, 9, 4).expect("texels")
        );
        assert_eq!(
            region.addressed_from(region),
            texels(0, 0, 12, 8).expect("texels")
        );
        assert_eq!(
            (scissor.x(), scissor.y(), scissor.width(), scissor.height()),
            (3, 10, 9, 4)
        );
        assert_eq!((scissor.right(), scissor.bottom()), (12, 14));
    }

    #[test]
    fn an_origin_offset_is_the_origin_of_the_attachment_inside() {
        let outer = AttachmentOrigin::new(-30, 40);
        assert_eq!(outer.offset(5, -5), AttachmentOrigin::new(-25, 35));
        assert_eq!(
            AttachmentOrigin::ROOT.offset(5, -5),
            AttachmentOrigin::new(5, -5)
        );
    }
}
