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

mod desk;
mod facts;
mod outline;
mod reader;
mod subject;
mod timeline;
mod tree;
mod view;

pub use subject::Subject;
pub use view::{Inspector, InspectorState};
