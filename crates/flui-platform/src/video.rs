//! Videos the application holds (ADR-0604): what was asked of one, what it does and why the two
//! differ, where it is, and what the system's player implements.
//!
//! A widget acquires [`Videos`] through `ctx.capability::<VideoCapability>()` and opens a
//! [`HeldVideo`], which outlives the widgets that show it. The marker and the handles live in this
//! contract crate because framework widgets name them; the player reaches them through a
//! [`VideoEngine`] that a capability crate's provider builds.
//!
//! What a stop of the player means, when a video has a player at all and where it is between two
//! reports is decided here, once, for every engine, the scripted one included.

mod course;
mod engine;
mod held;
mod rules;
mod state;

pub use engine::{
    EngineClock, EngineVideo, OrderId, PicturePlace, SeekId, Stop, VideoEnd, VideoEngine,
    VideoOrder,
};
pub use held::{HeldVideo, Sight, VideoCapability, VideoShowing, Videos};
pub use rules::{AudioMixing, SeekTo, Speed, VideoRules, VideoSource, Volume};
pub use state::{
    Hold, Length, Playing, Position, VideoEngineState, VideoFacts, VideoFailure, VideoFailureKind,
    VideoState,
};
