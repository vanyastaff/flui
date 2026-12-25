//! What a position over a node meets, and what the node's entry of a hit path carries.

use flui_interaction::pointer::{HitMetadata, HitTestBehavior};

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
}

impl Hit {
    /// The child alone: the node is hit where its child is. What a node without the hook meets.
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
        }
    }

    /// The same, and the node joins the path of every hit below it, one that lets the position
    /// through included: for a node whose entry speaks for its whole subtree.
    #[must_use]
    pub const fn joining(mut self) -> Self {
        self.joins_below = true;
        self
    }

    /// Whether the node keeps a position from the expanded hit areas of its neighbours: it is
    /// hit itself, and its child is not asked.
    pub(super) const fn is_barrier(self) -> bool {
        !self.asks_child && self.own.blocks_below()
    }
}

/// What a node's entry of a hit path carries.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct Targets {
    /// A value for a searcher of the path, which downcasts it without knowing the node.
    pub metadata: Option<HitMetadata>,
}

impl Targets {
    /// An entry that carries nothing.
    pub const NONE: Self = Self { metadata: None };

    /// The same, with `metadata`.
    #[must_use]
    pub fn with_metadata(mut self, metadata: Option<HitMetadata>) -> Self {
        self.metadata = metadata;
        self
    }
}
