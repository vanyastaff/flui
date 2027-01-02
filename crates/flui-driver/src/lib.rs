//! # `flui_driver`
//!
//! Drives a running FLUI app for tests, people and agents (ADR-0238): one API over every target,
//! the same methods the `flui drive` CLI and the `flui mcp` server reach.
//!
//! The app knows the truth: its trees, its frames, the input it received. Every debug FLUI app,
//! and a release build with the `driver` feature, serves it through its agent (ADR-0239). The
//! driver composes that truth with what only the OS can do, through a [`Lane`]: deliver real
//! input, and own the process.
//!
//! ```no_run
//! # #[cfg(feature = "headless")]
//! # fn counter() -> flui_widgets::Text { flui_widgets::Text::new("Count: 0") }
//! # #[cfg(feature = "headless")]
//! # fn main() -> flui_driver::Result<()> {
//! use flui_driver::{Driver, Launch};
//! use flui_testing::scenario::{Tester, find, matcher::value};
//!
//! let driver = Driver::launch(Launch::headless(counter))?;
//! let mut t = Tester::attach_any(driver);
//! t.tap(&find::button("Increment"));
//! t.expect(&find::id("count"), value("1"));
//! t.finish();
//! # Ok(())
//! # }
//! # #[cfg(not(feature = "headless"))]
//! # fn main() {}
//! ```
//!
//! - **Targets.** `Launch::headless` hosts a view in process on a virtual clock (feature
//!   `headless`); [`Launch::executable`] and [`Launch::cargo_example`] start an app on this host;
//!   [`Driver::attach`] connects to one already running. Code written against one runs against
//!   every other.
//! - **Input paths.** Every action takes the semantic, synthetic or OS path and its answer names
//!   the path taken. The default is synthetic everywhere; OS input is asked for, announced,
//!   guarded against the user's own input, isolated where it can be, and one session at a time on
//!   a host ([`os_input`]).
//! - **[`Explore`]** takes steps nobody wrote until something goes wrong, and answers the shortest
//!   list of them found that makes it go wrong again.
//! - **Failures** are typed ([`Error`]), one variant per wire code, and a check that could not be
//!   made is `cannot_verify` in the [`Report`](protocol::report::Report), never a pass.

pub mod browser;
mod client;
mod compose;
mod connection;
pub mod coordinates;
mod driver;
mod error;
pub mod explore;
mod interrupt;
pub mod lane;
mod launch;
#[cfg(all(feature = "mcp", any(unix, windows)))]
pub mod mcp;
pub mod os_input;
pub mod page_launch;
pub mod pixels;
pub mod projection;
#[cfg(feature = "references")]
pub mod references;
pub mod rows;
pub mod scenario;
#[cfg(any(unix, windows))]
pub mod session;
pub mod spare;
pub mod steps;
#[cfg(all(feature = "testing", any(unix, windows)))]
pub mod testing;
pub mod time_line;
pub mod trace;
pub mod untrusted_text;
mod window;

pub use client::call_by_name;
pub use connection::call_repeats;
#[cfg(any(unix, windows))]
pub use connection::socket::{Endpoint, local_name};
pub use driver::Driver;
pub use error::{AwaitedCondition, Error, Result};
pub use explore::Explore;
pub use flui_protocol::act::ActParams;
pub use flui_protocol::arguments::{ArgumentValue, ArgumentValues, CommandCall};
pub use flui_protocol::emulation::TextScale;
pub use flui_protocol::input::{
    Direction, DragParams, GestureOptions, InputPath, InputPolicy, LongPressParams, PinchParams,
    PressKeysParams, ScrollIntoViewParams, SwipeParams, TapParams, TypeMode, TypeTextParams,
};
pub use flui_protocol::locator::{Locator, Pick, StateFilter, TextMatch};
pub use flui_protocol::method;
pub use flui_protocol::session::Isolation;
pub use flui_protocol::wire::{ActionName, Role};
pub use interrupt::Interrupt;
pub use lane::Lane;
pub use launch::tree as process_tree;
pub use launch::{Artifact, Launch};
pub use scenario::{Scenario, WindowSpec};
pub use window::Window;

/// The wire vocabulary the API speaks: methods, parameters, outputs and errors.
pub use flui_protocol as protocol;
