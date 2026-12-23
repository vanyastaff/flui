//! Persistent, admitted clip expressions and bounded mature-curve lowering.
use std::sync::Arc;

use crate::{
    error::{Error, GeometryError, Result},
    record::budget::RecordingBudget,
    record::clip_geometry::{ValidatedAffine, ValidatedClip},
    record::command_ir::RecordError,
};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct MaskNode {
    pub(crate) bounds: [f32; 4],
    pub(crate) radii_x: [f32; 4],
    pub(crate) radii_y: [f32; 4],
    pub(crate) inverse: [f32; 4],
    pub(crate) translation: [f32; 4],
    /// Shape, operation, hard flag, fill rule. Corner order TL/TR/BR/BL.
    pub(crate) meta: [u32; 4],
    pub(crate) path_range: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct MaskEdge(pub(crate) [f32; 4]);
use flui_foundation::geometry::{Point, RRect, Radius, Rect};
use flui_painting::paint::{PathCommand, PathFillType};
use lyon::path::{PathEvent, iterator::Flattened};

pub(crate) const MAX_CLIP_DEPTH: usize = 64;
pub(crate) const MAX_CLIP_EDGES: usize = 512;
pub(crate) const MAX_PATH_COMMANDS: usize = 512;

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
    /// The draw's slot of the clip table, inside its scissor: one link is a
    /// rounded shape the slot is (`clip_geometry::rrect_slot`,
    /// `rsuperellipse_slot`), and the scissor holds the rest.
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
        let slot = match shape {
            ValidatedClip::Rect(rect) => {
                return if hard && lies_on_root_pixels(*rect, affine) {
                    Self::Scissor
                } else {
                    Self::Mask
                };
            }
            ValidatedClip::RRect(rrect) => super::clip_geometry::rrect_slot(*rrect),
            ValidatedClip::RSuperellipse(rse) => super::clip_geometry::rsuperellipse_slot(*rse),
            ValidatedClip::Path(_) => None,
        };
        // The slot `GpuStateStack` installs is mapped by the same matrix. A
        // shape no mask holds is drawn by its slot, near or not.
        let cut_by_slot = slot.is_some_and(|slot| {
            slot.mapped(&affine.matrix()).is_some_and(|mapping| {
                slot.is_as_near_as_a_mask(mapping) || !mask_holds(shape, affine)
            })
        });
        if cut_by_slot { Self::Slot } else { Self::Mask }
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

#[derive(Default)]
pub(crate) struct ClipTape {
    pub(crate) nodes: Vec<MaskNode>,
    pub(crate) edges: Vec<MaskEdge>,
    events: Vec<PathEvent>,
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
                    ValidatedClip::Path(path) => path.compute_bounds(),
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

    /// Lowers `self` into reusable `tape` buffers without allocating on warm frames.
    pub(crate) fn lower_into(&self, tape: &mut ClipTape) -> Result<()> {
        tape.nodes.clear();
        tape.edges.clear();
        tape.events.clear();
        if tape.nodes.capacity() < MAX_CLIP_DEPTH {
            tape.nodes
                .try_reserve_exact(MAX_CLIP_DEPTH - tape.nodes.len())
                .map_err(|source| Error::PreparedResourceAllocation {
                    resource: "clip nodes",
                    source,
                })?;
        }
        if tape.edges.capacity() < MAX_CLIP_EDGES {
            tape.edges
                .try_reserve_exact(MAX_CLIP_EDGES - tape.edges.len())
                .map_err(|source| Error::PreparedResourceAllocation {
                    resource: "clip edges",
                    source,
                })?;
        }
        let mut ordered = [None; MAX_CLIP_DEPTH];
        let mut cursor = self.0.as_deref();
        let mut count = 0;
        while let Some(link) = cursor {
            ordered[count] = Some(link);
            count += 1;
            cursor = link.parent.0.as_deref();
        }
        for link in ordered[..count].iter().rev().flatten() {
            let mut node = MaskNode {
                bounds: [0.0; 4],
                radii_x: [0.0; 4],
                radii_y: [0.0; 4],
                inverse: [1.0, 0.0, 0.0, 1.0],
                translation: [0.0; 4],
                meta: [
                    0,
                    u32::from(matches!(link.op, ClipOp::Difference)),
                    u32::from(link.hard),
                    0,
                ],
                path_range: [0; 4],
            };
            if let Some(inv) = link.affine.inverse_coefficients()? {
                node.inverse.copy_from_slice(&inv[..4]);
                node.translation[..2].copy_from_slice(&inv[4..]);
                pack_shape(&mut node, &link.shape)?;
                if let ValidatedClip::Path(path) = &link.shape {
                    node.meta[0] = 3;
                    node.meta[3] = u32::from(matches!(path.fill_type(), PathFillType::EvenOdd));
                    node.path_range[0] = tape.edges.len() as u32;
                    flatten_path(path, link.affine, &mut tape.events, &mut tape.edges)?;
                    node.path_range[1] = tape.edges.len() as u32 - node.path_range[0];
                }
            }
            tape.nodes.push(node);
        }
        Ok(())
    }
}

/// Writes the kind, bounds and radii of a rectangle, a rounded rectangle or a
/// rounded superellipse into `node`. A path's node reads its edges from the
/// tape and takes nothing here.
fn pack_shape(node: &mut MaskNode, shape: &ValidatedClip) -> Result<(), GeometryError> {
    match shape {
        ValidatedClip::Rect(rect) => node.bounds = pack_rect(*rect)?,
        ValidatedClip::RRect(rect) => {
            node.meta[0] = 1;
            node.bounds = pack_rect(rect.rect)?;
            let radii = normalize_radii(
                rect.rect,
                [
                    rect.top_left,
                    rect.top_right,
                    rect.bottom_right,
                    rect.bottom_left,
                ],
            );
            pack_radii(node, radii)?;
        }
        ValidatedClip::RSuperellipse(rect) => {
            node.meta[0] = 2;
            node.bounds = pack_rect(rect.outer_rect())?;
            // Hit testing reads the same normalized shape.
            let shape = rect.normalized();
            pack_radii(
                node,
                [
                    shape.tl_radius(),
                    shape.tr_radius(),
                    shape.br_radius(),
                    shape.bl_radius(),
                ],
            )?;
        }
        ValidatedClip::Path(_) => {}
    }
    Ok(())
}

/// Whether a mask node holds `shape`: its bounds and radii pack at the
/// node's precision ([`pack_shape`]), so lowering a chain with it will not
/// refuse the frame for them.
///
/// A clip that reads a shape out of a path asks before it gives up the
/// path's own node, which packs the contour's points and never an extent or
/// a radius: a box wider than [`GPU_CLIP_LIMIT`] between two points inside
/// it, an extent too thin for an `f32` at its position and a radius below
/// the smallest `f32` each pack as a path and not as a shape.
///
/// [`GPU_CLIP_LIMIT`]: crate::record::clip_geometry::GPU_CLIP_LIMIT
pub(crate) fn node_holds(shape: &ValidatedClip) -> bool {
    pack_shape(&mut bytemuck::Zeroable::zeroed(), shape).is_ok()
}

/// Whether a mask holds `shape` under `affine`: neither the shape nor the way
/// into its space refuses the frame when a chain with it is lowered.
fn mask_holds(shape: &ValidatedClip, affine: ValidatedAffine) -> bool {
    node_holds(shape) && affine.inverse_coefficients().is_ok()
}

fn packed(value: f64) -> Result<f32, GeometryError> {
    crate::record::clip_geometry::pack_clip_value(value, "clip payload")
}

fn pack_rect(rect: Rect<f64>) -> Result<[f32; 4], GeometryError> {
    let result = [
        packed(rect.left())?,
        packed(rect.top())?,
        packed(rect.width())?,
        packed(rect.height())?,
    ];
    let right = result[0] + result[2];
    let bottom = result[1] + result[3];
    if !right.is_finite()
        || !bottom.is_finite()
        || (rect.width() > 0.0 && right == result[0])
        || (rect.height() > 0.0 && bottom == result[1])
    {
        return Err(GeometryError::Unrepresentable {
            context: "clip bounds extent",
        });
    }
    Ok(result)
}

/// Radii fitted to `rect` by [`RRect::normalized`], the shape
/// `RRect::contains` hit-tests.
fn normalize_radii(rect: Rect<f64>, [tl, tr, br, bl]: [Radius<f64>; 4]) -> [Radius<f64>; 4] {
    let shape = RRect::new(rect, tl, tr, br, bl).normalized();
    [
        shape.top_left,
        shape.top_right,
        shape.bottom_right,
        shape.bottom_left,
    ]
}

fn pack_radii(node: &mut MaskNode, radii: [Radius<f64>; 4]) -> Result<(), GeometryError> {
    for (i, radius) in radii.into_iter().enumerate() {
        node.radii_x[i] = packed(radius.x)?;
        node.radii_y[i] = packed(radius.y)?;
    }
    Ok(())
}

fn point(p: Point<f64>) -> Result<lyon::math::Point, GeometryError> {
    Ok(lyon::math::point(packed(p.x)?, packed(p.y)?))
}

fn flatten_path(
    path: &flui_painting::paint::Path,
    affine: ValidatedAffine,
    events: &mut Vec<PathEvent>,
    edges: &mut Vec<MaskEdge>,
) -> Result<()> {
    // Conversion emits at most Begin+End per command, then one final End.
    let capacity = path.commands().len() * 2 + 1;
    events.clear();
    if events.capacity() < capacity {
        events
            .try_reserve_exact(capacity - events.len())
            .map_err(|source| Error::PreparedResourceAllocation {
                resource: "clip path events",
                source,
            })?;
    }
    let mut contour = None;
    for command in path.commands() {
        match command {
            PathCommand::MoveTo(p) => {
                if let Some((first, last)) = contour.take() {
                    events.push(PathEvent::End {
                        last,
                        first,
                        close: true,
                    });
                }
                let at = point(p)?;
                events.push(PathEvent::Begin { at });
                contour = Some((at, at));
            }
            PathCommand::Close => {
                if let Some((first, last)) = contour.take() {
                    events.push(PathEvent::End {
                        last,
                        first,
                        close: true,
                    });
                }
            }
            other => {
                let Some((_, ref mut last)) = contour else {
                    return Err(GeometryError::InvalidExtent.into());
                };
                let from = *last;
                let event = match other {
                    PathCommand::LineTo(p) => {
                        let to = point(p)?;
                        *last = to;
                        PathEvent::Line { from, to }
                    }
                    PathCommand::QuadraticTo(a, b) => {
                        let to = point(b)?;
                        *last = to;
                        PathEvent::Quadratic {
                            from,
                            ctrl: point(a)?,
                            to,
                        }
                    }
                    PathCommand::CubicTo(a, b, c) => {
                        let to = point(c)?;
                        *last = to;
                        PathEvent::Cubic {
                            from,
                            ctrl1: point(a)?,
                            ctrl2: point(b)?,
                            to,
                        }
                    }
                    PathCommand::MoveTo(_) | PathCommand::Close => {
                        unreachable!("BUG: contour control commands handled above")
                    }
                };
                events.push(event);
            }
        }
    }
    if let Some((first, last)) = contour {
        events.push(PathEvent::End {
            last,
            first,
            close: true,
        });
    }
    let m = affine.matrix().to_cols_array();
    // Frobenius norm bounds stretch even for shear, unlike largest column.
    let scale = m[0].hypot(m[1]).hypot(m[4].hypot(m[5]));
    let tolerance = (0.1 / scale) as f32;
    // With coordinates bounded by 2^20, Wang's cubic l is below 2^51.
    // tolerance >= 2^-35 bounds l/(8*tolerance)^2 below 2^115,
    // avoiding lyon's nonfinite segment-count fallback and u32 overflow.
    if !tolerance.is_finite() || tolerance < 1.0 / 34_359_738_368.0 {
        return Err(GeometryError::Unrepresentable {
            context: "clip flatten tolerance",
        }
        .into());
    }
    for event in Flattened::new(tolerance, events.iter().copied()) {
        let edge = match event {
            PathEvent::Line { from, to } => Some((from, to)),
            PathEvent::End { last, first, .. } if last != first => Some((last, first)),
            _ => None,
        };
        if let Some((from, to)) = edge {
            if edges.len() == MAX_CLIP_EDGES {
                return Err(Error::PreparedResourceLimit {
                    resource: "clip flattened edges",
                    requested: MAX_CLIP_EDGES + 1,
                    limit: MAX_CLIP_EDGES,
                });
            }
            if ![from.x, from.y, to.x, to.y].iter().all(|v| v.is_finite()) {
                return Err(GeometryError::NonFinite {
                    context: "flattened clip edge",
                }
                .into());
            }
            edges.push(MaskEdge([from.x, from.y, to.x, to.y]));
        }
    }
    Ok(())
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
