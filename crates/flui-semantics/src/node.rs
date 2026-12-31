//! SemanticsNode - Individual node in the semantics tree
//!
//! Each semantics node represents accessible content and corresponds to
//! one or more render objects. Non-boundary render objects merge their
//! semantics into the nearest boundary ancestor.

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{RenderId, SemanticsId};

// Use our optimized types from flui-semantics
use crate::{configuration::SemanticsConfiguration, identity::AccessibilityNodeId};

/// What a node stands for. Every node pays for the largest variant, so a
/// region reached on less than its rect, which few are, keeps its hit rects
/// behind a box.
#[derive(Debug, Clone)]
enum NodeSource {
    Render(RenderId),
    /// An authored region and the render object that authored it: a pointer
    /// that reaches the host reaches the region under it.
    Region {
        id: crate::SemanticsRegionId,
        host: RenderId,
    },
    /// A region reached only on its hit rects.
    PartlyReached(Box<PartlyReached>),
}

/// A region and its host, as [`NodeSource::Region`], and where a pointer
/// reaches it, in the coordinates of the node's rect.
#[derive(Debug, Clone)]
struct PartlyReached {
    id: crate::SemanticsRegionId,
    host: RenderId,
    hit_rects: Box<[Rect<f64>]>,
}

// ============================================================================
// SEMANTICS NODE
// ============================================================================

/// A node in the semantics tree.
///
/// Each semantics node corresponds to one or more render objects in the
/// render tree. Non-boundary render objects are merged into their parent
/// semantics boundary.
///
/// # Contents
///
/// - Properties for screen readers (label, hint, value)
/// - Supported actions (tap, scroll, increase/decrease)
/// - Geometry for spatial navigation
/// - Tree structure (parent, children)
///
/// # Example
///
/// ```rust
/// use flui_semantics::{SemanticsAction, SemanticsActionHandler, SemanticsNode, SemanticsRole};
///
/// let mut node = SemanticsNode::new();
/// node.config_mut().set_label("Submit");
/// node.config_mut().set_role(SemanticsRole::Button);
/// node.config_mut()
///     .add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
///
/// assert!(node.has_been_annotated());
/// assert!(node.config().has_action(SemanticsAction::Click));
/// ```
#[derive(Debug, Clone, Default)]
pub struct SemanticsNode {
    // ========== Tree Structure ==========
    /// Parent node ID (None for root).
    parent: Option<SemanticsId>,

    /// Child node IDs.
    children: Vec<SemanticsId>,

    // ========== Cross-tree Reference ==========
    /// Render boundary or independently allocated authored content. Both kinds
    /// survive semantics-arena rebuilds under their identity authority.
    source: Option<NodeSource>,

    // ========== Semantic Configuration ==========
    /// Full semantic configuration (label, flags, actions, etc.).
    config: SemanticsConfiguration,

    // ========== Geometry ==========
    /// Where the node's coordinate space lies in its parent's; the root's
    /// lies in the window's.
    origin: Offset,
    /// Bounding rectangle, in the node's own space, as every geometry the
    /// node holds: content that moves whole moves one origin above it.
    rect: Rect<f64>,
    /// Unclipped geometry used only by ancestor reveal delivery: each
    /// [`Self::set_rect`] resets it to the rect, which
    /// [`Self::set_reveal_rect`] after it replaces. Not an `Option`, whose tag
    /// would cost every node a word.
    reveal_rect: Rect<f64>,
    /// No child is painted outside `rect`, so a child wholly outside it is
    /// off screen (a scrollable's content past its viewport).
    clips_children: bool,
    /// The node is the page of a popup, shown on a surface of its own (ADR-0536 §6): the window and
    /// the nodes above cut nothing from it, and its own rect cuts what is below.
    popup_page: bool,

    // ========== State ==========
    /// Whether this node is marked dirty and needs update.
    dirty: bool,
}

impl SemanticsNode {
    /// Creates a new empty semantics node.
    pub fn new() -> Self {
        Self {
            parent: None,
            children: Vec::new(),
            source: None,
            config: SemanticsConfiguration::new(),
            rect: Rect::ZERO,
            reveal_rect: Rect::ZERO,
            clips_children: false,
            popup_page: false,
            origin: Offset::ZERO,
            dirty: true,
        }
    }

    /// Associates this semantics boundary with its source render object.
    #[must_use]
    pub fn with_source_render_id(mut self, render_id: RenderId) -> Self {
        self.source = Some(NodeSource::Render(render_id));
        self
    }

    /// Associates independently addressable content with an allocated identity
    /// and the render object `host` that authored it. `hit_rects`, in the
    /// coordinates of the node's rect, are where a pointer reaches it when
    /// that is less than its rect: the glyph boxes of a link that wraps, or
    /// none when a clip leaves none of them; `None` when it is reached anywhere
    /// in its rect. The agent's actionability check reads them; they are not
    /// published. This replaces any render-boundary identity on the node.
    #[must_use]
    pub fn with_region(
        mut self,
        id: crate::SemanticsRegionId,
        host: RenderId,
        hit_rects: Option<Vec<Rect<f64>>>,
    ) -> Self {
        self.source = Some(match hit_rects {
            None => NodeSource::Region { id, host },
            Some(hit_rects) => NodeSource::PartlyReached(Box::new(PartlyReached {
                id,
                host,
                hit_rects: hit_rects.into_boxed_slice(),
            })),
        });
        self
    }

    /// Creates a node with a configuration.
    pub fn with_config(mut self, config: SemanticsConfiguration) -> Self {
        self.config = config;
        self
    }

    // ========== Tree Structure ==========

    /// Returns the parent node ID.
    #[inline]
    pub fn parent(&self) -> Option<SemanticsId> {
        self.parent
    }

    /// Sets the parent node ID.
    pub fn set_parent(&mut self, parent: Option<SemanticsId>) {
        self.parent = parent;
    }

    /// Returns the child node IDs.
    #[inline]
    pub fn children(&self) -> &[SemanticsId] {
        &self.children
    }

    /// Adds a child node ID.
    pub fn add_child(&mut self, child: SemanticsId) {
        if !self.children.contains(&child) {
            self.children.push(child);
        }
    }

    /// Appends `child` when the caller (`SemanticsTree::add_child`) has already
    /// established via `child.parent()` that `child` is not attached under this
    /// parent, avoiding an `O(N)` duplicate scan per child (`O(N^2)` over a
    /// wide list).
    pub(crate) fn push_unique_child(&mut self, child: SemanticsId) {
        debug_assert!(
            !self.children.contains(&child),
            "BUG: push_unique_child called for an already-attached child"
        );
        self.children.push(child);
    }

    /// Lists `children`, whose parent links the tree has set.
    pub(crate) fn set_children(&mut self, children: Vec<SemanticsId>) {
        self.children = children;
    }

    /// Removes a child node ID.
    pub fn remove_child(&mut self, child: SemanticsId) {
        self.children.retain(|&id| id != child);
    }

    /// Clears all children.
    pub fn clear_children(&mut self) {
        self.children.clear();
    }

    // ========== Cross-tree Reference ==========

    /// Returns the render object that forms this semantics boundary.
    #[inline]
    pub fn source_render_id(&self) -> Option<RenderId> {
        match &self.source {
            Some(NodeSource::Render(id)) => Some(*id),
            _ => None,
        }
    }

    /// The render object that authored this region node, and the region's
    /// published identity; `None` for a render boundary or an unbound node.
    #[inline]
    pub(crate) fn hosted_region(&self) -> Option<(RenderId, AccessibilityNodeId)> {
        match &self.source {
            Some(NodeSource::Region { id, host }) => Some((*host, id.accessibility_id())),
            Some(NodeSource::PartlyReached(region)) => {
                Some((region.host, region.id.accessibility_id()))
            }
            Some(NodeSource::Render(_)) | None => None,
        }
    }

    /// Where a pointer reaches this region node, in the coordinates of its
    /// rect, when that is less than its rect; `None` for any other node.
    pub(crate) fn hit_rects(&self) -> Option<&[Rect<f64>]> {
        match &self.source {
            Some(NodeSource::PartlyReached(region)) => Some(&region.hit_rects),
            _ => None,
        }
    }

    /// Returns the stable OS-facing identity of a render boundary or authored
    /// region, or `None` for an unbound manually-created node.
    #[inline]
    pub fn accessibility_id(&self) -> Option<AccessibilityNodeId> {
        self.source.as_ref().map(|source| match source {
            NodeSource::Render(id) => AccessibilityNodeId::from(*id),
            NodeSource::Region { id, .. } => id.accessibility_id(),
            NodeSource::PartlyReached(region) => region.id.accessibility_id(),
        })
    }

    // ========== Semantic Configuration ==========

    /// Returns the semantic configuration.
    #[inline]
    pub fn config(&self) -> &SemanticsConfiguration {
        &self.config
    }

    /// Returns mutable reference to semantic configuration.
    #[inline]
    pub fn config_mut(&mut self) -> &mut SemanticsConfiguration {
        self.dirty = true;
        &mut self.config
    }

    /// Sets the semantic configuration.
    pub fn set_config(&mut self, config: SemanticsConfiguration) {
        self.config = config;
        self.dirty = true;
    }

    /// Returns the label text.
    #[inline]
    pub fn label(&self) -> Option<&str> {
        self.config.label()
    }

    /// Returns the value text.
    #[inline]
    pub fn value(&self) -> Option<&str> {
        self.config.value()
    }

    /// Returns the hint text.
    #[inline]
    pub fn hint(&self) -> Option<&str> {
        self.config.hint()
    }

    // ========== Geometry ==========

    /// Where the node's coordinate space lies in its parent's.
    ///
    /// The node's rect, reveal rect, hit rects and text runs, and the origins
    /// of its children, are in the node's own space.
    /// [`SemanticsTree::window_origin`](crate::SemanticsTree::window_origin)
    /// adds the origins up, and publication sets this one as the AccessKit
    /// node's transform.
    #[inline]
    pub fn origin(&self) -> Offset {
        self.origin
    }

    /// Moves the node's coordinate space, and with it the node and everything
    /// below it. An origin that is not finite puts it where the parent's is.
    pub fn set_origin(&mut self, origin: Offset) {
        self.origin = if origin.is_finite() {
            origin
        } else {
            Offset::ZERO
        };
        self.dirty = true;
    }

    /// Puts the node, whose geometry is in the window's coordinates, into a
    /// space of its own that lies at `window_origin` in the window.
    ///
    /// The rects and the text runs move back by as much;
    /// [`Self::set_origin`] says where the space lies in the parent's.
    pub fn enter_space(&mut self, window_origin: Offset) {
        if window_origin == Offset::ZERO {
            return;
        }
        let back = -window_origin;
        self.rect = self.rect.translate_offset(back);
        self.reveal_rect = self.reveal_rect.translate_offset(back);
        if let Some(NodeSource::PartlyReached(region)) = &mut self.source {
            for rect in &mut region.hit_rects {
                *rect = rect.translate_offset(back);
            }
        }
        self.config.translate_text(back);
        self.dirty = true;
    }

    /// Returns the bounding rectangle, in the node's own space.
    #[inline]
    pub fn rect(&self) -> Rect<f64> {
        self.rect
    }

    /// Sets the bounding rectangle, and the reveal rect to it.
    pub fn set_rect(&mut self, rect: Rect<f64>) {
        self.rect = rect;
        self.reveal_rect = rect;
        self.dirty = true;
    }

    /// Sets the bounding rectangle to what clips leave of the node, whose reveal rect stays.
    pub fn set_shown_rect(&mut self, rect: Rect<f64>) {
        self.rect = rect;
        self.dirty = true;
    }

    /// Retain the render source's unclipped logical geometry, in the node's
    /// own space, after [`Self::set_rect`].
    pub fn set_reveal_rect(&mut self, rect: Rect<f64>) {
        self.reveal_rect = rect;
    }

    /// The unclipped geometry a reveal scrolls to, in the node's own space.
    pub fn reveal_rect(&self) -> Rect<f64> {
        self.reveal_rect
    }

    /// Declare that no child is painted outside this node's rect, so a child
    /// wholly outside it is off screen, as content past a scrollable's
    /// viewport is. Assembly derives it from the paint clips.
    pub fn set_clips_children(&mut self, clips: bool) {
        if self.clips_children != clips {
            self.clips_children = clips;
            self.dirty = true;
        }
    }

    /// Whether no child is painted outside this node's rect.
    #[must_use]
    pub fn clips_children(&self) -> bool {
        self.clips_children
    }

    /// Declare the node the page of a popup, which is shown whole on a surface past whatever holds
    /// it. Assembly derives it from the render object.
    pub fn set_popup_page(&mut self, page: bool) {
        if self.popup_page != page {
            self.popup_page = page;
            self.dirty = true;
        }
    }

    /// Whether the node is the page of a popup.
    #[must_use]
    pub fn is_popup_page(&self) -> bool {
        self.popup_page
    }

    // ========== State ==========

    /// Returns true if this node is dirty.
    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Marks this node as clean.
    pub fn mark_clean(&mut self) {
        self.dirty = false;
    }

    /// Marks this node as dirty.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    // ========== Annotation Checking ==========

    /// Returns whether semantic payload was assigned to this node.
    pub fn has_been_annotated(&self) -> bool {
        self.config.has_been_annotated()
    }

    // ========== Merging ==========

    /// Absorbs another node's configuration into this one.
    ///
    /// Used when a non-boundary render object's semantics should be merged
    /// into its parent boundary. Delegates to
    /// [`SemanticsConfiguration::absorb`] while preserving this node's source
    /// render-object geometry. A merged descendant contributes payload, not a
    /// larger accessibility hit region.
    ///
    /// **Naming**: named `absorb` for consistency with
    /// [`SemanticsConfiguration::absorb`], which does the actual merging;
    /// this is a convenience that keeps the node's own geometry.
    pub fn absorb(&mut self, other: &SemanticsNode) {
        self.config.absorb(&other.config);
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semantics_node_holds_no_more_than_144_bytes_beside_its_configuration() {
        let overhead =
            std::mem::size_of::<SemanticsNode>() - std::mem::size_of::<SemanticsConfiguration>();
        assert!(
            overhead <= 144,
            "SemanticsNode overhead above SemanticsConfiguration must be <= 144 bytes, got {overhead}"
        );
    }
}
