//! Persistent, admitted clip expressions.
use std::sync::Arc;

use flui_foundation::geometry::{RRect, Rect};
use flui_painting::paint::PathCommand;
use glam::{DAffine2, DVec2, Vec2, dvec2};

use smallvec::SmallVec;

use crate::{
    error::{GeometryError, Result},
    record::{
        budget::RecordingBudget,
        clip_contour::{ClipContours, on_grid},
        clip_geometry::{ValidatedAffine, ValidatedClip},
        clip_slot::ClipSlot,
        command_ir::RecordError,
        ink::PixelBox,
    },
};

pub(crate) const MAX_CLIP_DEPTH: usize = 64;
/// The most commands a path clip may hold.
pub(crate) const MAX_PATH_COMMANDS: usize = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClipOp {
    Intersect,
    Difference,
}

/// What cuts a draw the way its clip chain does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ClipForm {
    /// Nothing: the chain is empty.
    #[default]
    Unclipped,
    /// The draw's scissor: every link is a rectangle that leaves whole pixels
    /// ([`held_pixels`]).
    Scissor,
    /// The draw's slot of the clip table, inside its scissor: the slot is one
    /// link's shape ([`ClipSlot`]), and the scissor holds the rest.
    Slot,
    /// A coverage mask alone.
    Mask,
}

impl ClipForm {
    /// The form of a chain of form `self` under one more link.
    fn with(self, link: Self) -> Self {
        match (self, link) {
            (Self::Mask, _) | (_, Self::Mask) | (Self::Slot, Self::Slot) => Self::Mask,
            (Self::Slot, _) | (_, Self::Slot) => Self::Slot,
            (_, link) => link,
        }
    }

    /// The form of a chain of this link alone.
    fn of_link(shape: &ValidatedClip, affine: ValidatedAffine, op: ClipOp, hard: bool) -> Self {
        if op != ClipOp::Intersect {
            return Self::Mask;
        }
        match shape {
            ValidatedClip::Rect(rect) if held_pixels(*rect, affine, hard).is_some() => {
                Self::Scissor
            }
            // `GpuStateStack` holds the slot of the same shape and matrix.
            _ if Self::slot_of(shape, affine, hard).is_some() => Self::Slot,
            _ => Self::Mask,
        }
    }

    /// The slot an intersection with `shape` is cut by where one is near it, a
    /// rectangle as a rounded one of square corners; `None` for a rectangle a
    /// scissor cuts ([`held_pixels`]).
    pub(crate) fn slot_of(
        shape: &ValidatedClip,
        affine: ValidatedAffine,
        hard: bool,
    ) -> Option<ClipSlot> {
        let matrix = affine.matrix();
        match shape {
            ValidatedClip::RRect(rrect) => ClipSlot::rrect(*rrect, &matrix, hard),
            ValidatedClip::RSuperellipse(rse) => ClipSlot::rsuperellipse(*rse, &matrix, hard),
            ValidatedClip::Rect(rect) if held_pixels(*rect, affine, hard).is_none() => {
                ClipSlot::rrect(RRect::from_rect(*rect), &matrix, hard)
            }
            ValidatedClip::Rect(_) | ValidatedClip::Path(_) => None,
        }
    }
}

/// Which of the shapes of a clip cut a draw.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ClipSubset {
    /// The one at this place among them, or none where they all hold it whole.
    By(Option<usize>),
    /// More than one.
    BySeveral,
}

/// Which of `shapes` cut what is drawn over `ink`.
pub(crate) fn what_cuts(shapes: &[ClipSlot], ink: PixelBox) -> ClipSubset {
    let mut cutting = (0..shapes.len()).filter(|&at| !shapes[at].holds(ink));
    match (cutting.next(), cutting.next()) {
        (cut, None) => ClipSubset::By(cut),
        (_, Some(_)) => ClipSubset::BySeveral,
    }
}

/// The root pixels an intersection with `rect` leaves under `affine`, where it
/// leaves each of them whole, so that a scissor is the clip: `rect` stands
/// upright there, and is hard, which keeps the pixels whose centre it holds, or
/// has every edge between two pixels. `None` for every other.
///
/// A centre on the left or the top edge is held and one on the right or the
/// bottom is not, as in a mask. The edges are told on a mask's grid ([`on_grid`]),
/// which takes out what an `f64` rounds off: an edge at 25 scaled by 1.1 stands
/// at 27.500000000000004, and one of a turned box at -8.9e-16. An antialiased
/// edge is told in the `f32` its geometry is drawn by besides.
pub(crate) fn held_pixels(
    rect: Rect<f64>,
    affine: ValidatedAffine,
    hard: bool,
) -> Option<Rect<f64>> {
    let matrix = affine.matrix();
    let upright = (matrix.x_axis.y == 0.0 && matrix.y_axis.x == 0.0)
        || (matrix.x_axis.x == 0.0 && matrix.y_axis.y == 0.0);
    if !upright {
        return None;
    }
    let bounds = affine.map_bounds(rect).ok()??;
    let whole = |corner: &DVec2| corner.as_vec2().fract() == Vec2::ZERO;
    if !hard && !corners_of(bounds).iter().all(whole) {
        return None;
    }
    Some(pixels_centred_in(bounds))
}

/// The left top and right bottom corners of `bounds` on a mask's grid.
fn corners_of(bounds: Rect<f64>) -> [DVec2; 2] {
    [
        on_grid(dvec2(bounds.left(), bounds.top())),
        on_grid(dvec2(bounds.right(), bounds.bottom())),
    ]
}

/// The pixels whose centres `bounds` holds, as [`held_pixels`] tells them.
pub(crate) fn pixels_centred_in(bounds: Rect<f64>) -> Rect<f64> {
    let [first, last] = corners_of(bounds).map(|corner| (corner - 0.5).ceil());
    Rect::from_ltrb(first.x, first.y, last.x, last.y)
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ClipChain(Option<Arc<ClipLink>>);

#[derive(Debug)]
struct ClipLink {
    parent: ClipChain,
    shape: ValidatedClip,
    affine: ValidatedAffine,
    op: ClipOp,
    hard: bool,
    depth: usize,
    /// The form of the chain that ends in this link.
    form: ClipForm,
    /// [`ClipLinks::moves`].
    moves: bool,
}

impl ClipLink {
    /// Whether a link of these parts cuts exactly where this one does. Paths
    /// are not compared: theirs would cost their length.
    fn is_repeated_by(
        &self,
        shape: &ValidatedClip,
        affine: ValidatedAffine,
        op: ClipOp,
        hard: bool,
    ) -> bool {
        let same_shape = match (&self.shape, shape) {
            (ValidatedClip::Rect(a), ValidatedClip::Rect(b)) => a == b,
            (ValidatedClip::RRect(a), ValidatedClip::RRect(b)) => a == b,
            (ValidatedClip::RSuperellipse(a), ValidatedClip::RSuperellipse(b)) => a == b,
            _ => false,
        };
        same_shape && self.op == op && self.hard == hard && self.affine.matrix() == affine.matrix()
    }

    /// The root pixels' extent of the shape, empty for one without area.
    fn root_bounds(&self) -> Result<Rect<f64>> {
        let local = match &self.shape {
            ValidatedClip::Rect(rect) => *rect,
            ValidatedClip::RRect(rrect) => rrect.rect,
            ValidatedClip::RSuperellipse(rse) => rse.outer_rect(),
            ValidatedClip::Path(clip) => clip.bounds,
        };
        Ok(self.affine.map_bounds(local)?.unwrap_or(Rect::ZERO))
    }

    /// The whole root pixels an intersection with the shape can leave a part of.
    fn root_pixels(&self) -> Result<Rect<f64>> {
        if let ValidatedClip::Rect(rect) = self.shape
            && let Some(held) = held_pixels(rect, self.affine, self.hard)
        {
            return Ok(held);
        }
        let bounds = self.root_bounds()?;
        // Told as [`held_pixels`] tells an antialiased edge.
        let low = on_grid(dvec2(bounds.left(), bounds.top()))
            .as_vec2()
            .floor();
        let high = on_grid(dvec2(bounds.right(), bounds.bottom()))
            .as_vec2()
            .ceil();
        Ok(Rect::from_ltrb(
            low.x.into(),
            low.y.into(),
            high.x.into(),
            high.y.into(),
        ))
    }
}

const MAX_POOLED_CLIP_LINKS: usize = 256;

/// Per-painter pool of single-owner `Arc<ClipLink>` allocations recycled via
/// `Arc::get_mut` at frame end so steady-state clips allocate zero heap memory.
#[derive(Debug, Default)]
pub(crate) struct ClipLinkPool {
    frame_links: Vec<Arc<ClipLink>>,
    free_links: Vec<Arc<ClipLink>>,
}

impl ClipLinkPool {
    /// Reclaims any frame-local `ClipLink`s whose `Arc` refcount returned to 1
    /// after segment replay finished, walking children before parents.
    pub(crate) fn recycle_frame(&mut self) {
        while let Some(mut arc) = self.frame_links.pop() {
            if let Some(link) = Arc::get_mut(&mut arc) {
                link.parent = ClipChain::default();
                link.shape = ValidatedClip::Rect(Rect::ZERO);
                if self.free_links.len() < MAX_POOLED_CLIP_LINKS {
                    self.free_links.push(arc);
                }
            }
        }
    }

    /// Releases all pooled `ClipLink` allocations under critical memory pressure.
    pub(crate) fn clear(&mut self) {
        self.recycle_frame();
        self.free_links.clear();
        self.free_links.shrink_to_fit();
        self.frame_links.shrink_to_fit();
    }
}

/// How a link is kept beside the ones above it.
#[derive(Debug)]
pub(crate) struct ClipLinks<'p> {
    /// Where its allocation comes from.
    pub(crate) pool: &'p mut ClipLinkPool,
    /// Whether a motion track moves it, or a clip in whose scope it stands
    /// ([`GpuStateStack::hold_clip_links`](crate::record::state_stack::GpuStateStack::hold_clip_links)).
    /// One that repeats the last is a link of its own then.
    pub(crate) moves: bool,
}

impl PartialEq for ClipChain {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}
impl Eq for ClipChain {}

impl std::hash::Hash for ClipChain {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        let identity = self.0.as_ref().map_or(0, |link| Arc::as_ptr(link) as usize);
        std::hash::Hash::hash(&identity, state);
    }
}

impl ClipChain {
    /// The device rectangle each rectangle link of the chain cuts at, its
    /// rectangle under the transform it was captured with, innermost first.
    #[cfg(test)]
    pub(crate) fn rects(&self) -> Vec<Rect<f64>> {
        let mut rects = Vec::new();
        let mut cursor = self.0.as_deref();
        while let Some(link) = cursor {
            if let ValidatedClip::Rect(rect) = link.shape
                && let Ok(Some(device)) = link.affine.map_bounds(rect)
            {
                rects.push(device);
            }
            cursor = link.parent.0.as_deref();
        }
        rects
    }

    /// The chain's links by value, innermost first: what two chains built
    /// apart (two frames, two painters) compare by where identity cannot.
    #[cfg(test)]
    pub(crate) fn describe(&self) -> String {
        use std::fmt::Write as _;
        let mut text = String::new();
        let mut cursor = self.0.as_deref();
        while let Some(link) = cursor {
            let _ = write!(
                text,
                "[{:?} {:?} {:?} {}]",
                link.shape, link.affine, link.op, link.hard
            );
            cursor = link.parent.0.as_deref();
        }
        text
    }

    /// Conservative root-space output bound; Difference never shrinks it.
    /// None is unbounded. A disjoint or singular intersection is empty.
    pub(crate) fn root_bounds(&self) -> Result<Option<Rect<f64>>> {
        self.meet(ClipLink::root_bounds)
    }

    /// The part common to what `extent` answers for every link that intersects,
    /// empty where they are apart.
    fn meet(&self, extent: impl Fn(&ClipLink) -> Result<Rect<f64>>) -> Result<Option<Rect<f64>>> {
        self.links()
            .filter(|link| link.op == ClipOp::Intersect)
            .try_fold(None, |met: Option<Rect<f64>>, link| {
                let extent = extent(link)?;
                Ok(Some(met.map_or(extent, |met| {
                    met.intersect(&extent).unwrap_or(Rect::ZERO)
                })))
            })
    }

    /// The links, innermost first.
    fn links(&self) -> impl Iterator<Item = &ClipLink> {
        std::iter::successors(self.0.as_deref(), |link| link.parent.0.as_deref())
    }

    /// Inward integer device-pixel rectangle inside which every link of `self`
    /// is an axis-aligned rectangle intersection with unit coverage.
    ///
    /// Returns `None` when `self` is unclipped or when any link subtracts
    /// (`ClipOp::Difference`), rotates or shears off the device axes, or clips
    /// to a rounded corner, superellipse or path. Both hard-edged and
    /// anti-aliased rectangular links evaluate to full coverage (`1.0`) at
    /// every pixel inside `[left.ceil(), top.ceil(), right.floor(), bottom.floor()]`.
    pub(crate) fn axis_aligned_interior(&self) -> Option<Rect<f64>> {
        let mut result: Option<Rect<f64>> = None;
        let mut cursor = self.0.as_deref();
        while let Some(link) = cursor {
            if link.op != ClipOp::Intersect {
                return None;
            }
            let local = match &link.shape {
                ValidatedClip::Rect(rect) => *rect,
                ValidatedClip::RRect(rrect)
                    if [
                        rrect.top_left,
                        rrect.top_right,
                        rrect.bottom_right,
                        rrect.bottom_left,
                    ]
                    .into_iter()
                    .all(|r| r.x == 0.0 && r.y == 0.0) =>
                {
                    rrect.rect
                }
                _ => return None,
            };
            let snapped = if link.affine.is_empty() {
                Rect::ZERO
            } else {
                let matrix = link.affine.matrix();
                let axis_aligned = (matrix.x_axis.y == 0.0 && matrix.y_axis.x == 0.0)
                    || (matrix.x_axis.x == 0.0 && matrix.y_axis.y == 0.0);
                if !axis_aligned {
                    return None;
                }
                match link.affine.map_bounds(local).ok()? {
                    None => Rect::ZERO,
                    Some(mapped) => {
                        let left = mapped.left().ceil();
                        let top = mapped.top().ceil();
                        let right = mapped.right().floor();
                        let bottom = mapped.bottom().floor();
                        if !left.is_finite()
                            || !top.is_finite()
                            || !right.is_finite()
                            || !bottom.is_finite()
                            || right <= left
                            || bottom <= top
                        {
                            Rect::ZERO
                        } else {
                            Rect::from_ltrb(left, top, right, bottom)
                        }
                    }
                }
            };
            result = Some(match result {
                Some(previous) => previous.intersect(&snapped).unwrap_or(Rect::ZERO),
                None => snapped,
            });
            cursor = link.parent.0.as_deref();
        }
        result
    }

    pub(crate) fn has_antialias(&self) -> bool {
        let mut cursor = self.0.as_deref();
        while let Some(link) = cursor {
            if !link.hard {
                return true;
            }
            cursor = link.parent.0.as_deref();
        }
        false
    }
    pub(crate) fn is_unclipped(&self) -> bool {
        self.0.is_none()
    }

    /// What cuts a draw the way this chain does, told link by link as the
    /// chain is recorded.
    pub(crate) fn form(&self) -> ClipForm {
        self.0
            .as_ref()
            .map_or(ClipForm::Unclipped, |link| link.form)
    }

    /// The slot that cuts a chain of the form [`ClipForm::Slot`]; `None` for every other form.
    #[cfg(test)]
    pub(crate) fn slot(&self) -> Option<ClipSlot> {
        match self.form() {
            ClipForm::Slot => self.shapes()?.first().copied(),
            ClipForm::Unclipped | ClipForm::Scissor | ClipForm::Mask => None,
        }
    }

    /// The slots a scissor leaves of the chain, innermost first, where it is these shapes and
    /// rectangles a scissor holds; `None` for a chain with a link only a mask cuts by.
    /// A pixel inside all of them but one is cut by that one alone, so a draw the others hold
    /// whole needs no mask, though the form of its chain is [`ClipForm::Mask`].
    ///
    /// `None` for several where a motion track moves one: which of them cut a draw changes from
    /// tick to tick, and a mask that comes or goes cuts a corner that stands, which no damage of
    /// the tick holds, by a few levels otherwise.
    pub(crate) fn shapes(&self) -> Option<SmallVec<[ClipSlot; 2]>> {
        let mut shapes = SmallVec::new();
        let mut moves = false;
        for link in self.links() {
            moves |= link.moves;
            let slot = match link.op {
                ClipOp::Intersect => ClipForm::slot_of(&link.shape, link.affine, link.hard),
                ClipOp::Difference => return None,
            };
            if let Some(slot) = slot {
                shapes.push(slot);
            } else if ClipForm::of_link(&link.shape, link.affine, link.op, link.hard)
                == ClipForm::Mask
            {
                return None;
            }
        }
        (shapes.len() < 2 || !moves).then_some(shapes)
    }

    /// What cuts a quad over `bounds`, and the shape that does where one alone has a slot. A shape
    /// that holds the quad whole cuts none of its pixels.
    pub(crate) fn cut_over(&self, bounds: Rect<f64>) -> (ClipForm, Option<ClipSlot>) {
        match (self.form(), self.shapes()) {
            (ClipForm::Slot | ClipForm::Mask, Some(shapes)) => {
                match what_cuts(&shapes, PixelBox::of(bounds).rounded_out()) {
                    ClipSubset::By(None) => (ClipForm::Scissor, None),
                    ClipSubset::By(Some(at)) => (ClipForm::Slot, Some(shapes[at])),
                    ClipSubset::BySeveral => (ClipForm::Mask, None),
                }
            }
            (ClipForm::Slot, None) => (ClipForm::Mask, None),
            (form, _) => (form, None),
        }
    }

    /// The whole root pixels the chain can leave a part of, `None` where no
    /// link intersects: the clip itself for a chain of the form
    /// [`ClipForm::Scissor`], and what a scissor beside the slot holds for one
    /// of the form [`ClipForm::Slot`].
    pub(crate) fn root_pixels(&self) -> Result<Option<Rect<f64>>> {
        self.meet(ClipLink::root_pixels)
    }

    pub(crate) fn append(
        &self,
        shape: ValidatedClip,
        affine: ValidatedAffine,
        op: ClipOp,
        hard: bool,
        budget: &mut RecordingBudget,
    ) -> Result<Self, RecordError> {
        self.append_inner(shape, affine, op, hard, budget, None)
    }

    pub(crate) fn append_pooled(
        &self,
        shape: ValidatedClip,
        affine: ValidatedAffine,
        op: ClipOp,
        hard: bool,
        budget: &mut RecordingBudget,
        links: ClipLinks<'_>,
    ) -> Result<Self, RecordError> {
        self.append_inner(shape, affine, op, hard, budget, Some(links))
    }

    fn append_inner(
        &self,
        shape: ValidatedClip,
        affine: ValidatedAffine,
        op: ClipOp,
        hard: bool,
        budget: &mut RecordingBudget,
        links: Option<ClipLinks<'_>>,
    ) -> Result<Self, RecordError> {
        if let Some(error) = budget.error() {
            return Err(error);
        }
        if affine.is_empty() && matches!(op, ClipOp::Difference) {
            return Ok(self.clone());
        }
        // An edge between two pixels leaves no part of one to be antialiased.
        let hard = hard
            || matches!(shape, ValidatedClip::Rect(rect) if held_pixels(rect, affine, hard).is_some());
        // Membership in a shape twice is membership in it once, so a clip repeated
        // over itself is the chain it repeats, slot included.
        if links.as_ref().is_none_or(|links| !links.moves)
            && (self.0.as_ref()).is_some_and(|last| last.is_repeated_by(&shape, affine, op, hard))
        {
            return Ok(self.clone());
        }
        let depth = self.0.as_ref().map_or(1, |node| node.depth + 1);
        if depth > MAX_CLIP_DEPTH {
            let error = RecordError::Limit {
                resource: "clip chain depth",
                requested: depth,
                limit: MAX_CLIP_DEPTH,
            };
            budget.record_error(error.clone());
            return Err(error);
        }
        let commands = shape.as_path().map_or(0, |path| path.commands().len());
        if commands > MAX_PATH_COMMANDS {
            let error = RecordError::Geometry(GeometryError::PathCommandLimit {
                requested: commands,
                limit: MAX_PATH_COMMANDS,
            });
            budget.record_error(error.clone());
            return Err(error);
        }
        let form = self
            .form()
            .with(ClipForm::of_link(&shape, affine, op, hard));
        // Conservatively charge shared COW command storage for each admitted
        // owner, plus the Arc's two counters; this is not allocator RSS.
        let bytes = std::mem::size_of::<ClipLink>()
            + 2 * std::mem::size_of::<usize>()
            + commands * std::mem::size_of::<PathCommand>();
        if !budget.charge(bytes, 1) {
            return Err(budget
                .error()
                .expect("BUG: failed clip admission records its error"));
        }
        let arc = if let Some(ClipLinks { pool, moves }) = links {
            let arc = if let Some(mut recycled) = pool.free_links.pop() {
                let link = Arc::get_mut(&mut recycled)
                    .expect("BUG: free_links only stores single-owner Arc<ClipLink>");
                link.parent = self.clone();
                link.shape = shape;
                link.affine = affine;
                link.op = op;
                link.hard = hard;
                link.depth = depth;
                link.form = form;
                link.moves = moves;
                recycled
            } else {
                Arc::new(ClipLink {
                    parent: self.clone(),
                    shape,
                    affine,
                    op,
                    hard,
                    depth,
                    form,
                    moves,
                })
            };
            pool.frame_links.push(Arc::clone(&arc));
            arc
        } else {
            Arc::new(ClipLink {
                parent: self.clone(),
                shape,
                affine,
                op,
                hard,
                depth,
                form,
                moves: false,
            })
        };
        Ok(Self(Some(arc)))
    }

    /// Lays the links out on the pixels of a mask of `extent`, whose first is the
    /// root pixel `first`, for no more than `most` work.
    pub(crate) fn contours_into(
        &self,
        first: DVec2,
        extent: (u32, u32),
        most: usize,
        contours: &mut ClipContours,
    ) -> Result<()> {
        contours.start(extent, most);
        let mut links = [None; MAX_CLIP_DEPTH];
        let mut cursor = self.0.as_deref();
        for place in &mut links {
            let Some(link) = cursor else { break };
            *place = Some(link);
            cursor = link.parent.0.as_deref();
        }
        for link in links.iter().rev().flatten() {
            let to_pixels = DAffine2::from_translation(-first) * link.affine.affine();
            contours.push(&link.shape, to_pixels, link.op, link.hard)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{RRect, Rect};

    use super::{ClipChain, ClipOp};
    use crate::record::{
        budget::RecordingBudget,
        clip_geometry::{ValidatedAffine, ValidatedClip},
    };

    #[test]
    fn empty_inner_rect_under_difference_or_non_rect_ancestor_returns_none() {
        let mut budget = RecordingBudget::default_frame();
        let identity = ValidatedAffine::try_new(glam::DMat4::IDENTITY).expect("identity");
        let rotated = ValidatedAffine::try_new(glam::DMat4::from_rotation_z(0.4)).expect("rotated");
        let outer_shape =
            ValidatedClip::rect(Rect::from_xywh(0.0, 0.0, 100.0, 100.0)).expect("outer");
        let empty_shape = ValidatedClip::rect(Rect::ZERO).expect("empty");
        let singular =
            ValidatedAffine::try_new(glam::DMat4::from_scale(glam::DVec3::new(0.0, 1.0, 1.0)))
                .expect("singular");

        let diff_parent = ClipChain::default()
            .append(
                outer_shape.clone(),
                identity,
                ClipOp::Difference,
                true,
                &mut budget,
            )
            .expect("difference parent");
        let empty_under_diff = diff_parent
            .append(
                empty_shape.clone(),
                identity,
                ClipOp::Intersect,
                true,
                &mut budget,
            )
            .expect("empty under difference");
        assert_eq!(empty_under_diff.axis_aligned_interior(), None);

        let singular_under_diff = diff_parent
            .append(
                outer_shape.clone(),
                singular,
                ClipOp::Intersect,
                true,
                &mut budget,
            )
            .expect("singular under difference");
        assert_eq!(singular_under_diff.axis_aligned_interior(), None);

        let rotated_parent = ClipChain::default()
            .append(
                outer_shape.clone(),
                rotated,
                ClipOp::Intersect,
                true,
                &mut budget,
            )
            .expect("rotated parent");
        let empty_under_rotated = rotated_parent
            .append(
                empty_shape.clone(),
                identity,
                ClipOp::Intersect,
                true,
                &mut budget,
            )
            .expect("empty under rotated");
        assert_eq!(empty_under_rotated.axis_aligned_interior(), None);

        let rounded_shape = ValidatedClip::rrect(RRect::from_rect_circular(
            Rect::from_xywh(0.0, 0.0, 100.0, 100.0),
            8.0,
        ))
        .expect("rounded");
        let rounded_parent = ClipChain::default()
            .append(
                rounded_shape,
                identity,
                ClipOp::Intersect,
                false,
                &mut budget,
            )
            .expect("rounded parent");
        let empty_under_rounded = rounded_parent
            .append(
                empty_shape.clone(),
                identity,
                ClipOp::Intersect,
                true,
                &mut budget,
            )
            .expect("empty under rounded");
        assert_eq!(empty_under_rounded.axis_aligned_interior(), None);

        let rect_parent = ClipChain::default()
            .append(outer_shape, identity, ClipOp::Intersect, true, &mut budget)
            .expect("rect parent");
        let empty_under_rect = rect_parent
            .append(empty_shape, identity, ClipOp::Intersect, true, &mut budget)
            .expect("empty under rect");
        assert_eq!(empty_under_rect.axis_aligned_interior(), Some(Rect::ZERO));

        let fractional = ClipChain::default()
            .append(
                ValidatedClip::rect(Rect::from_xywh(13.9, 14.1, 60.0, 60.0)).expect("fractional"),
                identity,
                ClipOp::Intersect,
                true,
                &mut budget,
            )
            .expect("fractional chain");
        assert_eq!(
            fractional.axis_aligned_interior(),
            Some(Rect::from_ltrb(14.0, 15.0, 73.0, 74.0))
        );
    }
}
