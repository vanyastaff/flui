//! What a position over a node meets, and what the node's entry of a hit path carries.

use flui_foundation::RenderId;
use flui_interaction::pointer::{
    CursorRequest, HitMetadata, HitTestBehavior, HitTestEntry, MouseRegionTarget,
    MouseTrackerAnnotation, PanZoomTarget, PointerTarget, ScrollTarget, SmartZoomTarget,
};

/// What a position in a node's own area meets: whether the child is asked, and how the node
/// itself is hit where the child is not. A position outside the area meets nothing, whatever
/// this says.
///
/// A node that asks its child is hit wherever the child is, and lies behind it.
///
/// ```
/// # use flui_foundation::inspect::Inspect;
/// # use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, Through};
/// /// Takes every hit over it while it is `down`.
/// #[derive(RenderConfig, Inspect)]
/// struct RenderShutter {
///     #[affects(none)]
///     down: bool,
/// }
///
/// impl Render for RenderShutter {
///     type Children = Through;
///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
///         .hit(|shutter| if shutter.down { Hit::ABSORB } else { Hit::CHILD });
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub(super) asks_child: bool,
    pub(super) own: HitTestBehavior,
    pub(super) joins_below: bool,
    pub(super) lets_through: bool,
}

impl Hit {
    /// The child alone: the node is hit where its child is.
    pub const CHILD: Self = Self::behind_child(HitTestBehavior::DeferToChild);

    /// Neither the child nor the node: the position goes on to what lies below.
    pub const NOTHING: Self = Self {
        asks_child: false,
        ..Self::CHILD
    };

    /// The node, which hides its child and what lies below. It is a barrier: a neighbour's
    /// expanded hit area takes no position that lands on it.
    pub const ABSORB: Self = Self {
        asks_child: false,
        ..Self::behind_child(HitTestBehavior::Opaque)
    };

    /// The child first, and where it is not hit, the node as `own` says.
    #[must_use]
    pub const fn behind_child(own: HitTestBehavior) -> Self {
        Self {
            asks_child: true,
            own,
            joins_below: false,
            lets_through: false,
        }
    }

    /// The same, and the node joins the path of every hit below it, one that lets the position
    /// through included: for a node whose entry speaks for its whole subtree.
    #[must_use]
    pub const fn joining(mut self) -> Self {
        self.joins_below = true;
        self
    }

    /// The same, and what lies below is asked too, wherever the node or its child is hit: for a
    /// node that observes the pointer and keeps it from nothing.
    #[must_use]
    pub const fn letting_through(mut self) -> Self {
        self.lets_through = true;
        self
    }

    /// Whether the node keeps a position from the expanded hit areas of its neighbours: it is
    /// hit itself, and its child is not asked.
    pub(super) const fn is_barrier(self) -> bool {
        !self.asks_child && self.own.blocks_below() && !self.lets_through
    }
}

/// What a node's entry of a hit path carries: the identities of the handlers its owner registered
/// in the interaction lane, the cursor over it, and a value for a searcher of the path. All of it
/// is data; no handler lives in a render object (ADR-0027).
///
/// ```
/// use flui_interaction::events::CursorIcon;
/// use flui_interaction::pointer::CursorRequest;
/// use flui_rendering::layout::Targets;
///
/// let link = Targets::NONE.with_cursor(CursorRequest::Show(CursorIcon::Pointer.into()));
/// assert!(link.pointer.is_none());
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Targets {
    /// Receives every pointer event over the node. Each one on the path does, leaf first, and
    /// none can keep it from the next.
    pub pointer: Option<PointerTarget>,
    /// Competes for a wheel tick or a trackpad scroll: the first on the path, leaf first, whose
    /// handler stops the event acts on it. A scrollable stops one only where it can move, so a
    /// nested one hands the wheel to the outer at its end.
    pub scroll: Option<ScrollTarget>,
    /// Competes for a trackpad pan or pinch, as [`scroll`](Self::scroll) does for a wheel.
    pub pan_zoom: Option<PanZoomTarget>,
    /// Competes for the platform's smart zoom, as [`scroll`](Self::scroll) does for a wheel.
    pub smart_zoom: Option<SmartZoomTarget>,
    /// The region whose enter, hover and exit handlers the mouse runs.
    pub mouse: Option<MouseRegionTarget>,
    /// The cursor over the node, or the wish that the next entry of the path says.
    pub cursor: CursorRequest,
    /// A value for a searcher of the path, which downcasts it without knowing the node: a drag
    /// finds what it moves over by it.
    ///
    /// [`UNMARKED`] where there is none: an `Option` would take a word more in every node that holds
    /// its targets.
    metadata: HitMetadata,
}

/// What [`Targets::metadata`] reads as `None`.
struct Unmarked;
const UNMARKED: HitMetadata = HitMetadata::constant(|| &Unmarked);

impl Default for Targets {
    fn default() -> Self {
        Self::NONE
    }
}

impl Targets {
    /// An entry that carries nothing.
    pub const NONE: Self = Self {
        pointer: None,
        scroll: None,
        pan_zoom: None,
        smart_zoom: None,
        mouse: None,
        cursor: CursorRequest::Defer,
        metadata: UNMARKED,
    };

    /// The same, with `pointer`.
    #[must_use]
    pub fn with_pointer(mut self, pointer: Option<PointerTarget>) -> Self {
        self.pointer = pointer;
        self
    }

    /// The same, with `scroll`.
    #[must_use]
    pub fn with_scroll(mut self, scroll: Option<ScrollTarget>) -> Self {
        self.scroll = scroll;
        self
    }

    /// The same, with `pan_zoom`.
    #[must_use]
    pub fn with_pan_zoom(mut self, pan_zoom: Option<PanZoomTarget>) -> Self {
        self.pan_zoom = pan_zoom;
        self
    }

    /// The same, with `smart_zoom`.
    #[must_use]
    pub fn with_smart_zoom(mut self, smart_zoom: Option<SmartZoomTarget>) -> Self {
        self.smart_zoom = smart_zoom;
        self
    }

    /// The same, with `mouse`.
    #[must_use]
    pub fn with_mouse(mut self, mouse: Option<MouseRegionTarget>) -> Self {
        self.mouse = mouse;
        self
    }

    /// The same, with `cursor`.
    #[must_use]
    pub fn with_cursor(mut self, cursor: CursorRequest) -> Self {
        self.cursor = cursor;
        self
    }

    /// The same, with `metadata`.
    #[must_use]
    pub fn with_metadata(mut self, metadata: Option<HitMetadata>) -> Self {
        self.metadata = metadata.unwrap_or(UNMARKED);
        self
    }

    /// The value [`with_metadata`](Self::with_metadata) set, or `None` where it set none.
    #[must_use]
    pub fn metadata(&self) -> Option<&HitMetadata> {
        let unmarked = self.metadata.downcast_ref::<Unmarked>().is_some();
        (!unmarked).then_some(&self.metadata)
    }

    /// The entry of the node `id`.
    pub(crate) fn into_entry(self, id: RenderId) -> HitTestEntry {
        let metadata = self.metadata().cloned();
        let mut entry = HitTestEntry::new(id).cursor_request(self.cursor);
        if let Some(pointer) = self.pointer {
            entry = entry.pointer_target(pointer);
        }
        if let Some(scroll) = self.scroll {
            entry = entry.scroll_target(scroll);
        }
        if let Some(pan_zoom) = self.pan_zoom {
            entry = entry.pan_zoom_target(pan_zoom);
        }
        if let Some(smart_zoom) = self.smart_zoom {
            entry = entry.smart_zoom_target(smart_zoom);
        }
        if let Some(mouse) = self.mouse {
            entry = entry.mouse_annotation(MouseTrackerAnnotation::new(id, mouse));
        }
        if let Some(metadata) = metadata {
            entry = entry.metadata(metadata);
        }
        entry
    }
}
