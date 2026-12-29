//! Where a node keeps the constraints of its last layout and the geometry it
//! produced.
//!
//! Every slot of the render slab is as large as the larger of the two
//! protocols' nodes, so the record each protocol keeps inline is paid by
//! every node. A box record (a `Size` and a `BoxConstraints`) is kept
//! inline. A sliver record is three times that, and slivers are a handful
//! per scrollable, so it lives behind one allocation made on its first
//! write: a sliver that never lays out allocates nothing, and the box
//! nodes that fill the tree stop paying for sliver geometry.

use std::cell::Cell;
use std::fmt::Debug;

use flui_foundation::geometry::Size;

use crate::constraints::{BoxConstraints, SliverConstraints, SliverGeometry};

/// A protocol's store for the constraints of a node's last layout and the
/// geometry that layout produced. Each half is set and cleared on its own.
pub trait LayoutRecord<G, C>: Default + Clone + Debug {
    /// The geometry of the last layout, if one was recorded.
    fn geometry(&self) -> Option<&G>;
    /// The constraints of the last layout, if they were recorded.
    fn constraints(&self) -> Option<&C>;
    /// Records `geometry`, replacing any earlier one.
    fn set_geometry(&mut self, geometry: G);
    /// Records `constraints`, replacing any earlier ones.
    fn set_constraints(&mut self, constraints: C);
    /// Forgets the geometry.
    fn clear_geometry(&mut self);
    /// Forgets the constraints.
    fn clear_constraints(&mut self);
    /// Which layout this is the record of: bumped every time the node is laid out for real, past the
    /// short-circuit, so a node whose cached geometry was reused does not advance.
    ///
    /// Paired with `RenderState::placed_generation` on the node's children: a child is part of this
    /// layout exactly when its `placed_generation` equals this value. **Paint and hit-test** read
    /// that comparison and skip the rest.
    ///
    /// Starts at 1, the value `placed_generation` starts at, so an untouched parent and its
    /// untouched children agree: see that field for why "no evidence" has to mean "placed". The
    /// first real layout advances this to 2 and stamps the children it laid out, which is the first
    /// moment the two can differ. The record keeps it because its own padding has the room, which
    /// every node of the tree would otherwise pay for.
    fn generation(&self) -> &Cell<u32>;
}

/// The box protocol's record, kept inline.
///
/// Two `Option`s would spend a tag word each; the two presence bits share
/// the padding after the values instead. An absent half holds a zero value
/// that no accessor returns.
#[derive(Debug, Clone)]
pub struct BoxLayoutRecord {
    size: Size,
    constraints: BoxConstraints,
    has_size: bool,
    has_constraints: bool,
    generation: Cell<u32>,
}

impl Default for BoxLayoutRecord {
    fn default() -> Self {
        Self {
            size: Size::ZERO,
            constraints: BoxConstraints::ZERO,
            has_size: false,
            has_constraints: false,
            generation: Cell::new(1),
        }
    }
}

impl LayoutRecord<Size, BoxConstraints> for BoxLayoutRecord {
    #[inline]
    fn generation(&self) -> &Cell<u32> {
        &self.generation
    }

    #[inline]
    fn geometry(&self) -> Option<&Size> {
        self.has_size.then_some(&self.size)
    }

    #[inline]
    fn constraints(&self) -> Option<&BoxConstraints> {
        self.has_constraints.then_some(&self.constraints)
    }

    #[inline]
    fn set_geometry(&mut self, geometry: Size) {
        self.size = geometry;
        self.has_size = true;
    }

    #[inline]
    fn set_constraints(&mut self, constraints: BoxConstraints) {
        self.constraints = constraints;
        self.has_constraints = true;
    }

    #[inline]
    fn clear_geometry(&mut self) {
        self.size = Size::ZERO;
        self.has_size = false;
    }

    #[inline]
    fn clear_constraints(&mut self) {
        self.constraints = BoxConstraints::ZERO;
        self.has_constraints = false;
    }
}

/// The sliver protocol's record, out of line and allocated on its first
/// write. Clearing keeps the allocation: the next layout writes it again.
#[derive(Debug, Clone)]
pub struct SliverLayoutRecord {
    parts: Option<Box<SliverLayoutParts>>,
    generation: Cell<u32>,
}

impl Default for SliverLayoutRecord {
    fn default() -> Self {
        Self {
            parts: None,
            generation: Cell::new(1),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct SliverLayoutParts {
    geometry: Option<SliverGeometry>,
    constraints: Option<SliverConstraints>,
}

impl SliverLayoutRecord {
    fn parts_mut(&mut self) -> &mut SliverLayoutParts {
        self.parts.get_or_insert_with(Box::default)
    }
}

impl LayoutRecord<SliverGeometry, SliverConstraints> for SliverLayoutRecord {
    #[inline]
    fn generation(&self) -> &Cell<u32> {
        &self.generation
    }

    #[inline]
    fn geometry(&self) -> Option<&SliverGeometry> {
        self.parts.as_ref()?.geometry.as_ref()
    }

    #[inline]
    fn constraints(&self) -> Option<&SliverConstraints> {
        self.parts.as_ref()?.constraints.as_ref()
    }

    fn set_geometry(&mut self, geometry: SliverGeometry) {
        self.parts_mut().geometry = Some(geometry);
    }

    fn set_constraints(&mut self, constraints: SliverConstraints) {
        self.parts_mut().constraints = Some(constraints);
    }

    fn clear_geometry(&mut self) {
        if let Some(parts) = &mut self.parts {
            parts.geometry = None;
        }
    }

    fn clear_constraints(&mut self) {
        if let Some(parts) = &mut self.parts {
            parts.constraints = None;
        }
    }
}
