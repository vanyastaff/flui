//! Persistent, admitted clip expressions.
use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::paint::PathCommand;
use glam::DAffine2;

use crate::{
    error::{GeometryError, Result},
    record::{
        budget::RecordingBudget,
        clip_contour::ClipContours,
        clip_geometry::{ValidatedAffine, ValidatedClip},
        clip_slot::ClipSlot,
        command_ir::RecordError,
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
    /// The draw's scissor: every link is an upright hard rectangle whose edges
    /// lie on whole root pixels.
    Scissor,
    /// The draw's slot of the clip table, inside its scissor: the slot is one
    /// link's rounded shape ([`ClipSlot`]), and the scissor holds the rest.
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
        let matrix = affine.matrix();
        let slot = match shape {
            ValidatedClip::Rect(rect) => {
                return if hard && lies_on_root_pixels(*rect, affine) {
                    Self::Scissor
                } else {
                    Self::Mask
                };
            }
            ValidatedClip::RRect(rrect) => ClipSlot::rrect(*rrect, &matrix, hard),
            ValidatedClip::RSuperellipse(rse) => ClipSlot::rsuperellipse(*rse, &matrix, hard),
            ValidatedClip::Path(_) => None,
        };
        // `GpuStateStack` holds the slot of the same shape and matrix.
        if slot.is_some() {
            Self::Slot
        } else {
            Self::Mask
        }
    }
}

/// Whether `affine` keeps `rect` upright with every edge on a whole root
/// pixel, so the scissor recorded with it (`GpuStateStack::clip_content_rect`)
/// is the clip. Geometry and scissors are packed into the `f32` lattice, so
/// an `f64` rounding of a device pixel ratio does not count.
fn lies_on_root_pixels(rect: Rect<f64>, affine: ValidatedAffine) -> bool {
    let matrix = affine.matrix();
    if matrix.x_axis.y != 0.0
        || matrix.y_axis.x != 0.0
        || matrix.x_axis.x <= 0.0
        || matrix.y_axis.y <= 0.0
    {
        return false;
    }
    affine.map_bounds(rect).is_ok_and(|bounds| {
        bounds.is_some_and(|bounds| {
            [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
                .into_iter()
                .all(|edge| (edge as f32).fract() == 0.0)
        })
    })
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
        let mut result: Option<Rect<f64>> = None;
        let mut cursor = self.0.as_deref();
        while let Some(link) = cursor {
            if matches!(link.op, ClipOp::Intersect) {
                let local = match &link.shape {
                    ValidatedClip::Rect(rect) => *rect,
                    ValidatedClip::RRect(rect) => rect.rect,
                    ValidatedClip::RSuperellipse(rect) => rect.outer_rect(),
                    ValidatedClip::Path(clip) => clip.bounds,
                };
                let Some(mapped) = link.affine.map_bounds(local)? else {
                    return Ok(Some(Rect::ZERO));
                };
                result = Some(match result {
                    Some(previous) => previous.intersect(&mapped).unwrap_or(Rect::ZERO),
                    None => mapped,
                });
            }
            cursor = link.parent.0.as_deref();
        }
        Ok(result)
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
        pool: &mut ClipLinkPool,
    ) -> Result<Self, RecordError> {
        self.append_inner(shape, affine, op, hard, budget, Some(pool))
    }

    fn append_inner(
        &self,
        shape: ValidatedClip,
        affine: ValidatedAffine,
        op: ClipOp,
        hard: bool,
        budget: &mut RecordingBudget,
        pool: Option<&mut ClipLinkPool>,
    ) -> Result<Self, RecordError> {
        if let Some(error) = budget.error() {
            return Err(error);
        }
        if affine.is_empty() && matches!(op, ClipOp::Difference) {
            return Ok(self.clone());
        }
        // Membership in a shape twice is membership in it once, so a clip repeated
        // over itself is the chain it repeats, slot included.
        if self
            .0
            .as_ref()
            .is_some_and(|last| last.is_repeated_by(&shape, affine, op, hard))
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
        let arc = if let Some(pool) = pool {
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
            })
        };
        Ok(Self(Some(arc)))
    }

    /// Lays the links out on the pixels of a mask of `extent`, which
    /// `to_pixels` takes a root point to, for no more than `most` work.
    pub(crate) fn contours_into(
        &self,
        to_pixels: DAffine2,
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
            let to_pixels = to_pixels * link.affine.affine();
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
