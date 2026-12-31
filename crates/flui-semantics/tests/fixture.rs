//! A semantics tree assembled by hand, and the handles an agent reads it by.
//!
//! The agent tests (`locate`, `actionability`) share one shape: nodes numbered
//! by the render object that owns them, rectangles in the window's logical
//! pixels at a device ratio of 1, and a published tree to read.

use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect};
use flui_foundation::{RenderId, SemanticsId};
use flui_protocol::{tree::ElementId, tree::ElementRef, tree::WindowId};
use flui_semantics::{
    AccessibilityNodeId, Placement, SemanticsConfiguration, SemanticsIdentitySource, SemanticsNode,
    SemanticsOwner, SemanticsRegionId, TreeUpdate,
};

/// The render object that owns fixture node `index`, at count `count`: a fixture id, whose seal
/// 0 no owner leases.
pub fn render_id(index: u32, count: u32) -> RenderId {
    RenderId::fixture(
        index,
        flui_foundation::generation::Count::try_from(
            NonZeroU32::new(count).expect("a fixture count is non-zero"),
        )
        .expect("a fixture count is within its width"),
    )
}

/// The window the fixture tree is the root of.
pub fn window() -> WindowId {
    WindowId::nth(1).expect("a window handle is non-zero")
}

/// The wire handle of fixture node `index` at the first generation.
pub fn element(index: u32) -> ElementRef {
    element_of(render_id(index, 5))
}

/// The wire handle of the node `render` owns.
pub fn element_of(render: RenderId) -> ElementRef {
    ElementRef::new(
        window(),
        ElementId::from_u64(AccessibilityNodeId::from(render).as_u64())
            .expect("an accessibility id is non-zero"),
    )
}

pub fn placement() -> Placement {
    Placement::new(
        DevicePixelRatio::try_new(1.0).expect("1 is a ratio"),
        window(),
    )
}

/// An owner and the arena ids of the nodes put in it.
pub struct Fixture {
    pub owner: SemanticsOwner,
    ids: Vec<(u32, SemanticsId)>,
    regions: SemanticsIdentitySource,
    /// Each region added, with the render object that authored it and its node.
    authored: Vec<(SemanticsRegionId, RenderId, SemanticsId)>,
}

impl Fixture {
    pub fn new() -> Self {
        Self {
            owner: SemanticsOwner::new(Rc::new(|_: &TreeUpdate| {})),
            ids: Vec::new(),
            regions: SemanticsIdentitySource::default(),
            authored: Vec::new(),
        }
    }

    /// Node `index` under node `parent` (the root when `None`), laid out at
    /// `rect` as `(left, top, width, height)`, configured by `configure`.
    pub fn add(
        &mut self,
        parent: Option<u32>,
        index: u32,
        rect: (f64, f64, f64, f64),
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> &mut Self {
        self.add_generation(parent, index, 5, rect, configure)
    }

    /// As [`Self::add`], owned by a render object of `generation`.
    pub fn add_generation(
        &mut self,
        parent: Option<u32>,
        index: u32,
        generation: u32,
        (left, top, width, height): (f64, f64, f64, f64),
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> &mut Self {
        let mut node = SemanticsNode::new().with_source_render_id(render_id(index, generation));
        node.set_rect(Rect::from_ltwh(left, top, width, height));
        configure(node.config_mut());
        let id = self.owner.insert(node);
        match parent {
            Some(parent) => self.owner.add_child(self.id_of(parent), id),
            None => self.owner.set_root(Some(id)),
        }
        self.ids.push((index, id));
        self
    }

    /// As [`Self::add`], owned by `render`, an id its owner minted.
    pub fn add_render(
        &mut self,
        parent: Option<u32>,
        index: u32,
        render: RenderId,
        (left, top, width, height): (f64, f64, f64, f64),
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> &mut Self {
        let mut node = SemanticsNode::new().with_source_render_id(render);
        node.set_rect(Rect::from_ltwh(left, top, width, height));
        configure(node.config_mut());
        let id = self.owner.insert(node);
        match parent {
            Some(parent) => self.owner.add_child(self.id_of(parent), id),
            None => self.owner.set_root(Some(id)),
        }
        self.ids.push((index, id));
        self
    }

    /// A region under node `parent`, authored by the render object of fixture
    /// index `host` (which need not have a node), laid out at `rect` as
    /// `(left, top, width, height)`. Returns its wire handle.
    pub fn add_region(
        &mut self,
        parent: u32,
        host: u32,
        (left, top, width, height): (f64, f64, f64, f64),
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> ElementRef {
        let rect = Rect::from_ltwh(left, top, width, height);
        self.insert_region(parent, host, rect, None, Offset::ZERO, configure)
    }

    /// As [`Self::add_region`], for a region a pointer reaches only on
    /// `pieces` (a link that wraps, a box per line), its rect their union.
    pub fn add_wrapped_region(
        &mut self,
        parent: u32,
        host: u32,
        pieces: &[(f64, f64, f64, f64)],
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> ElementRef {
        self.add_wrapped_region_in_space(parent, host, pieces, Offset::ZERO, configure)
    }

    /// As [`Self::add_wrapped_region`], for a region whose own space lies at
    /// `space`.
    pub fn add_wrapped_region_in_space(
        &mut self,
        parent: u32,
        host: u32,
        pieces: &[(f64, f64, f64, f64)],
        space: Offset,
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> ElementRef {
        let pieces = pieces
            .iter()
            .map(|&(left, top, width, height)| Rect::from_ltwh(left, top, width, height))
            .collect::<Vec<Rect<f64>>>();
        let rect = pieces
            .iter()
            .copied()
            .reduce(|union, piece| union.union(&piece))
            .expect("a wrapped region has pieces");
        self.insert_region(parent, host, rect, Some(pieces), space, configure)
    }

    /// As [`Self::add_region`], for a region no pointer reaches: a run with no
    /// glyphs, such as a label with no text.
    pub fn add_unreached_region(
        &mut self,
        parent: u32,
        host: u32,
        (left, top, width, height): (f64, f64, f64, f64),
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> ElementRef {
        let rect = Rect::from_ltwh(left, top, width, height);
        self.insert_region(
            parent,
            host,
            rect,
            Some(Vec::new()),
            Offset::ZERO,
            configure,
        )
    }

    fn insert_region(
        &mut self,
        parent: u32,
        host: u32,
        rect: Rect<f64>,
        hit_rects: Option<Vec<Rect<f64>>>,
        space: Offset,
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> ElementRef {
        let [region] = self
            .regions
            .allocate(1)
            .expect("the fixture allocates few regions")[..]
        else {
            panic!("one region was asked for");
        };
        let mut node = SemanticsNode::new().with_region(region, render_id(host, 5), hit_rects);
        node.set_rect(rect);
        node.enter_space(space);
        node.set_origin(space);
        configure(node.config_mut());
        let id = self.owner.insert(node);
        self.owner.add_child(self.id_of(parent), id);
        self.authored.push((region, render_id(host, 5), id));
        ElementRef::new(
            window(),
            ElementId::from_u64(region.accessibility_id().as_u64())
                .expect("an accessibility id is non-zero"),
        )
    }

    /// A frame that assembled node `index` anew over `children`, as `configure` changes it: a
    /// child it no longer lists is left without a parent.
    pub fn rebuild(
        &mut self,
        index: u32,
        children: &[u32],
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> &mut Self {
        let id = self.id_of(index);
        let children: Vec<SemanticsId> = children.iter().map(|&child| self.id_of(child)).collect();
        let was = self.owner.tree().get(id).expect("the node is in the tree");
        let mut node = SemanticsNode::new()
            .with_source_render_id(render_id(index, 5))
            .with_config(was.config().clone());
        node.set_rect(was.rect());
        node.set_origin(was.origin());
        configure(node.config_mut());
        self.owner.tree_mut().replace_over(id, node, &children);
        self
    }

    /// A frame in which a clip leaves nothing of `region` for a pointer to reach, its rect as it
    /// was.
    pub fn unreach(&mut self, region: ElementRef) {
        let (identity, host, id) = *self
            .authored
            .iter()
            .find(|(identity, ..)| identity.accessibility_id().as_u64() == region.element.as_u64())
            .expect("the fixture authored that region");
        let node = self.owner.get_mut(id).expect("the region is in the tree");
        *node = std::mem::take(node).with_region(identity, host, Some(Vec::new()));
        self.owner.mark_dirty(id);
    }

    pub fn id_of(&self, index: u32) -> SemanticsId {
        self.ids
            .iter()
            .rev()
            .find(|(candidate, _)| *candidate == index)
            .map(|(_, id)| *id)
            .expect("the fixture has that node")
    }

    /// Publishes what has been added.
    pub fn flush(&mut self) -> &mut Self {
        self.owner.flush();
        self
    }
}
