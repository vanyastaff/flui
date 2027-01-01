//! A test is one [`Tester`] over a [`Connection`] (ADR-0400): the connection sets the depth, and
//! the tester's verbs, finders and matchers are the agent protocol's vocabulary, evaluated in the
//! application's runtime on every target.
//!
//! - [`Tester`]: the verbs, each with its `try_` twin; reads are turns with no frame, an act ends
//!   with an owner turn that drains what its frames queued, and a wait is the connection's.
//! - [`find`]: [`Find<One>`](Find) and `Find<Many>` over the protocol's
//!   [`Locator`].
//! - [`matcher`]: [`Matcher`]s, data that lowers to one protocol
//!   [`Condition`](flui_protocol::wait::Condition).
//! - [`gesture`]: [`Gesture`], multi-pointer, keyed and timed input as the protocol's
//!   [`ActionSequence`](flui_protocol::input::ActionSequence), which
//!   [`Tester::perform`] sends, and [`gesture::tap_at`], a tap at a point.
//! - [`HeldPointer`]: one pointer the test holds between its steps, for an assertion between a
//!   press and its release.
//! - [`Headless`]: a view mounted in process on a [`VirtualClock`], with its agent
//!   ([`ObservedWindow`]) or without ([`UnobservedWindow`], for cost scenarios); its frame is read
//!   in process through [`Tester::frame`] ([`crate::frame`]), its root view replaced with
//!   [`Tester::replace_root`], and what its platform reports written through
//!   [`Tester::platform`] ([`TestPlatform`]).
//! - [`WindowSpec`]: the window a scenario fixes (size, scale, platform, safe area), which a
//!   [`TestWindow`] is built to.
//! - [`TestError`] and its [`Diagnosis`]; [`TestReport`], what a test's end found.
//! - [`tree`]: reads of a whole semantics tree a snapshot returned, the children of one node and
//!   every node below the window.
//! - [`scenarios!`](crate::scenarios): a crate's scenarios for every target, listed once with
//!   their root and window, as a headless `#[test]` of each and an `each` over any connection.
//!
//! ```
//! use flui_testing::scenario::{Tester, find, matcher::exists};
//! use flui_widgets::{Center, Text};
//!
//! let mut t = Tester::mount(Center::new().child(Text::new("Hello")));
//! t.expect(&find::text("Hello"), exists());
//! ```

mod attach;
pub(crate) mod capture;
mod emulated;
mod error;
pub mod find;
pub mod gesture;
#[cfg(feature = "golden")]
mod golden;
mod headless;
mod held_pointer;
mod in_process;
mod layout_pin;
pub mod matcher;
mod platform;
mod report;
mod residue;
mod root;
mod scenarios;
mod target;
mod tester;
#[cfg(test)]
mod testing;
pub mod tree;
pub(crate) mod window;
pub(crate) use root::is_under_test;
pub(crate) use tester::Step;

pub use capture::{MissingName, StepCapture};

pub use emulated::EmulatedSettings;
pub use error::{Diagnosis, TestError};
pub use find::Find;
/// The device pixels of a logical one, as [`WindowSpec::scale`] takes them.
pub use flui_foundation::geometry::DevicePixelRatio;
/// The storage a [`WindowSpec`] mounts its application over (ADR-0264 §4: the double lives with
/// its contract, and this kit re-exports it because its API hands it out).
pub use flui_platform::testing::{MemoryStorage, ScriptedActivity, ScriptedAnswer};
/// A command by its label, with arguments where it takes some: what [`Tester::command`] is asked for.
pub use flui_protocol::arguments::{ArgumentValue, ArgumentValues, CommandCall};
/// A rule of the screen's audit: what [`Tester::audit`] runs and [`Tester::expect_finding`] names.
pub use flui_protocol::audit::AuditRule;
/// The connection a scenario for every target is written over (`fn name<C: Connection>`), and the
/// clock one that moves time asks for as well.
pub use flui_protocol::client::{ClockAdvance, Connection, FRAME, VirtualClock};
/// Where an element is in the window: what [`Tester::rect`] answers and a [`Gesture`] starts at.
pub use flui_protocol::geometry::{LogicalPoint, LogicalRect};
/// What a verb of [`Tester`] takes beside an element: where a swipe goes, and what typing does with
/// the text a field holds.
pub use flui_protocol::input::{Direction, TypeMode};
/// What [`Tester::inspect_widget_tree`] and [`Tester::inspect_render_tree`] answer.
pub use flui_protocol::inspect::{
    InspectField, InspectHandle, InspectLevel, InspectNode, InspectReading, InspectValue,
};
/// What a [`Find`] is made of where no function of [`find`] says it.
pub use flui_protocol::locator::{Locator, Pick, StateFilter, TextMatch};
/// The motion preference [`EmulatedSettings::motion`] takes.
pub use flui_protocol::native_recording::Motion;
/// What [`find::role`] looks for, and what [`Tester::semantics_action`] asks an element for.
pub use flui_protocol::wire::{ActionName, Role};
/// What [`Tester::find_all`], [`Tester::read`] and [`Tester::snapshot`] answer.
pub use flui_protocol::{
    locator::Match,
    tree::{Node, Place, Preorder, Tree},
};
pub use gesture::Gesture;
pub use headless::{Headless, ObservedWindow, UnobservedWindow};
pub use held_pointer::HeldPointer;
pub use matcher::Matcher;
pub use platform::{SnapshotTree, TestPlatform};
pub use report::TestReport;
pub use target::Target;
pub use tester::{Checks, SettledAt, StillFrame, Tester};
pub use window::{TestWindow, WindowSpec};
