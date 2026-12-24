//! What a run may have its tests count while they run.

use std::fmt::Debug;

use super::programs::{Build, Program};
use crate::error::CliResult;
use crate::interrupt::Stop;
use crate::runner::CargoCommand;

/// Builds the tests of a run so that they count something, and tells what they counted.
pub(super) trait Instrumentation: Debug {
    /// `cargo`, a `cargo test`, whose programs count.
    fn counted(&self, cargo: CargoCommand) -> CargoCommand;

    /// Has the tests of `program` write down what they count.
    fn count(&self, program: &mut Program);

    /// Tells what the programs of `build` counted. Nothing where none counted.
    ///
    /// # Errors
    ///
    /// What cannot be read or written of it, and [`CliError::Interrupted`](crate::error::CliError)
    /// once `stop` says so.
    fn report(&self, build: &Build, stop: &Stop) -> CliResult<()>;
}
