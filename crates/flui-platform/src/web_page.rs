//! Web pages the application holds (ADR-0597): their life, the rules they are held to, and what an
//! engine of the system implements.
//!
//! A widget acquires [`WebPages`] through `ctx.capability::<WebPageCapability>()` and opens a
//! [`HeldPage`], which outlives the widget that shows it. The marker and the handles live in this
//! contract crate because framework widgets name them; the engine reaches them through a
//! [`WebPageEngine`] that a capability crate's provider builds.
//!
//! What a page may do is decided here, once, for every engine, the scripted one included: an engine
//! asks ([`EngineEnd::may_go`]) and reports, and no code of the application runs inside its calls.

mod engine;
mod held;
mod rules;
mod state;

pub use engine::{EngineEnd, EnginePage, NavigationEnd, PageStep, WebPageEngine};
pub use held::{HeldPage, PageShowing, TextTooLong, WebPageCapability, WebPages};
pub use rules::{
    GoingBy, GoingTo, NavigationDecision, NavigationId, PageChannel, PageTarget, WebPageRules,
};
pub use state::{Loading, PageEngine, PageFacts, PageMessage, PageState, Refusals, WebContent};
