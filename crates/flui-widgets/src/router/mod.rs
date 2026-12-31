//! The typed [`Router`]: navigation state as a stack of route values whose
//! top is the current location (ADR-0330).
//!
//! An application declares its locations as a [`Routable`] type — a value per
//! screen, printed to and parsed from a
//! [`RoutePath`](flui_view::navigation::RoutePath) — and builds a `Router<R>` that places one page per value on a navigator it owns. A
//! descendant reaches a [`RouterHandle`] with `Router::of(ctx)` and drives the
//! stack with values (`push`, `replace`, `pop`) or with a location (`go`), and
//! reads the location back.
//!
//! Consecutive values of one `#[nest]` variant with equal prefix parameters form a
//! run, which the Router's navigator shows as one shell page; the [`Outlet`]
//! the shell places shows the run's values on a navigator of its own
//! (ADR-0443 §2).
//!
//! The navigator stays the page stack underneath (ADR-0330 §4): transitions,
//! heroes, `PopScope` and local history are properties of the pages the
//! router places. Its facade refuses pages that are not route values, keeps
//! admitting pageless popups such as dialogs, and every pop it makes reaches
//! the router's stack through an internal observer.
//!
//! This module sits above `navigator` and below `app`: it drives the
//! navigator, and the app builds on it.

mod blocker;
mod branches;
mod edit;
mod guard;
mod handle;
mod level;
mod level_routes;
mod link;
mod nested;
mod opening;
mod outlet;
mod page_stack;
mod parked;
mod placement;
mod recheck;
mod registration;
mod restore;
mod routable;
#[expect(
    clippy::module_inception,
    reason = "`router::router` follows the one-type family module naming of the catalog"
)]
mod router;
mod run;
mod scene;
mod slots;
mod stack_core;

/// What `#[derive(Routable)]` generates calls to, and the types the hidden
/// `Routable` methods name: no semver guarantee, and no caller outside the
/// generated code but this module.
#[doc(hidden)]
pub mod __derive;

pub use blocker::{
    BlockedNavigation, BlockerCause, BlockerDecision, NavigationBlocker, NavigationBlockerState,
};
pub use branches::{Branches, BranchesState};
/// `#[derive(Routable)]`: `to_path` and `from_path` from one
/// `#[route("…")]` pattern or one `#[nest("…")]` prefix per variant
/// (ADR-0330 §1, ADR-0443 §1).
pub use flui_macros::Routable;
pub use guard::{Guard, Navigation, NavigationCause};
pub use handle::{RouterError, RouterHandle};
pub use link::{LinkMode, RouteLink};
pub use nested::Nested;
pub use outlet::{Outlet, OutletState};
pub use recheck::Recheck;
pub use restore::{ParkedRun, ParkedRunError, Restore, RunStart, RunStartError};
pub use routable::Routable;
pub use router::{Router, RouterState};
pub use scene::{
    AdaptiveRouterScene, ListDetailStrategy, Scene, SceneStrategy, SinglePaneStrategy,
};
