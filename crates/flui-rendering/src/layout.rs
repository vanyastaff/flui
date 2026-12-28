//! Render objects written as a configuration (ADR-0521).
//!
//! An author writes a struct of what a node is configured with, derives [`RenderConfig`] and
//! [`Inspect`](flui_foundation::inspect::Inspect) for it, and says in its [`Render`] what kind of
//! children it has and which optional behaviour it adds ([`Hooks`]). The tree holds it in a
//! [`Mounted`], which is the render object; a view hands it over as a `flui_view::ConfiguredView`.
//!
//! The one kind of children so far is [`Through`]: the child is laid out in the node's own
//! constraints at its origin, in a box tree and in a sliver tree alike, so such a type writes no
//! layout. A type of any other kind implements [`RenderBox`](crate::traits::RenderBox) or
//! [`RenderSliver`](crate::traits::RenderSliver).
//!
//! ```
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
//! assert!(RenderObject::<BoxProtocol>::skip_paint(&curtain));
//! ```

mod anchor;
mod children;
mod config;
mod hit;
mod hooks;
mod mounted;
mod through;
mod tracked;
mod watched;

pub use anchor::SubtreeAnchor;
pub use children::{Children, Through};
#[doc(hidden)]
pub use config::OptionalPart;
pub use config::RenderConfig;
pub use hit::{Hit, Targets};
pub use hooks::{Boundary, Hooks, Line, Shown};
pub use mounted::{Mounted, Render};
#[doc(hidden)]
pub use tracked::{Judged, at_each_change};
pub use tracked::{Reading, Sampled, Track, Tracked};
#[doc(hidden)]
pub use watched::{HoldsWatched, Marking, Watches};
pub use watched::{Source, Watched};
