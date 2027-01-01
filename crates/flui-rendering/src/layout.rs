//! Render objects written as a configuration (ADR-0521).
//!
//! An author writes a struct of what a node is configured with, derives [`RenderConfig`] and
//! [`Inspect`](flui_foundation::inspect::Inspect) for it, and says in its [`Render`] what kind of
//! children it has and which optional behaviour it adds ([`Hooks`]). The tree holds it in a
//! [`Mounted`], which is the render object; a view hands it over as a `flui_view::ConfiguredView`.
//!
//! A type whose child is laid out in its own constraints at its origin has the children [`Through`],
//! in a box tree and in a sliver tree alike, and writes no layout. A sliver whose hooks compute from its
//! last layout, to be cut or decorated over all it can paint, says `Through<Kept>`
//! ([`LaidOutNode::laid`]). A box that gives its one child
//! another room, or stands it elsewhere, has the children [`One`] and writes one body,
//! [`BoxLayout::layout`], which lays it out and answers every question about its size. With [`Kept`]
//! the node also keeps where that was, for a hook that reads it ([`LaidOutNode::child_rect`]). A
//! box of several children has the children [`Many`] and the same body, given them in their order,
//! each with what the box is told of it ([`Kid::data`]). A type of any
//! other kind implements [`RenderBox`](crate::traits::RenderBox) or
//! [`RenderSliver`](crate::traits::RenderSliver).
//!
//! A box whose layout depends on the frames before it, or starts a motion, names what it remembers with
//! `#[remembers(..)]` and leaves both in the [`LayoutContext`] of its body, for the end of the
//! layout ([`Decides`]).
//!
//! ```
//! use flui_foundation::geometry::Size;
//! use flui_foundation::inspect::Inspect;
//! use flui_rendering::layout::{Hooks, Mounted, Render, RenderConfig, Through};
//! use flui_rendering::{RenderObject, RenderUpdateImpact, protocol::BoxProtocol};
//!
//! /// Leaves its child out of the picture while `hidden`, and keeps its place.
//! #[derive(RenderConfig, Inspect)]
//! struct RenderCurtain {
//!     #[affects(paint)]
//!     hidden: bool,
//! }
//!
//! impl Render for RenderCurtain {
//!     type Children = Through;
//!     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.skip_paint(|curtain| curtain.hidden);
//! }
//!
//! let mut curtain = Mounted::new(RenderCurtain { hidden: false });
//! let impact = curtain.update(&mut RenderCurtain { hidden: true });
//! assert_eq!(impact, RenderUpdateImpact::PAINT);
//! assert!(RenderObject::<BoxProtocol>::skip_paint(&curtain, Size::ZERO));
//! ```

mod anchor;
mod box_layout;
mod children;
mod config;
mod hit;
mod hooks;
mod memory;
mod mounted;
mod node;
mod pose;
mod room;
mod sampling;
mod shown;
mod stated;
mod tracked;
mod watched;

pub use anchor::SubtreeAnchor;
pub(crate) use box_layout::line_seen_from_above;
pub use box_layout::{BoxLayout, Kid, KidsOf, Laid};
pub use children::{
    Children, Forgotten, InBox, InSliver, KeepsPlace, Kept, Kids, Many, One, Peek, Through,
};
#[doc(hidden)]
pub use config::OptionalPart;
pub use config::RenderConfig;
pub use hit::{Hit, Targets};
pub use hooks::{Boundary, Hooks, Line, Runs};
pub(crate) use memory::Rerun;
pub use memory::{Decides, Gathers, LayoutContext, Memory, Verdict};
#[doc(hidden)]
pub use memory::{DueDraft, Leaves, Recall, Remembered, Settled};
pub use mounted::{Mounted, Render};
pub use pose::Pose;
pub use room::{End, Limit, Room};
pub use sampling::Sampling;
pub use shown::{LaidOutNode, Presented, SliverLaid};
#[doc(hidden)]
pub use stated::JudgedStated;
pub use stated::{Settles, Stated};
pub use tracked::{InMotion, ReadOff, Reading, Sampled, Track, Tracked};
#[doc(hidden)]
pub use tracked::{Judged, at_each_change};
#[doc(hidden)]
pub use watched::{HoldsWatched, Marking, Watches};
pub use watched::{Source, Watched};
