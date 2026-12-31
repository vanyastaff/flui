//! The window that looks into a running FLUI app: its four trees with each node joined to its
//! counterparts, its picture with what a click hits, and what every node says about itself.
//!
//! `flui inspect` starts it beside the app of the project; it connects as an observer, so a person,
//! a test or an agent goes on driving the app meanwhile. It is a FLUI app itself, so a defect of
//! FLUI can break it: `docs/testing.md` names the commands that read the same with none of FLUI's
//! drawing.
//!
//! [`Inspector`] is the window's root view and [`Subject`] the app it looks into, read on a
//! background thread.
//!
//! `flui inspect --trace` opens a trace of a driver session in the same window, with no app: the
//! steps of the session, and the window before and after each. [`Player`] is its root view then
//! and [`Recording`] the trace.
//!
//! `flui inspect --profile` shows a time line that was saved to a file: [`SavedTimeLine`].

mod deck;
mod desk;
mod facts;
mod ledger;
mod look;
mod outline;
mod reader;
mod recording;
mod saving;
mod subject;
mod timeline;
mod tracks;
mod tree;
mod view;
mod work;

pub use recording::Recording;
pub use subject::Subject;
pub use view::{Inspector, InspectorState, Player, PlayerState, SavedTimeLine, SavedTimeLineState};
