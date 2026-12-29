//! The first run of an application whose code is an image (ADR-0394 §1): the
//! launcher's process has no application of its own, so it runs the first
//! image's entry through the hand-over a restart opens (ADR-0393 §4 step 2)
//! and starts the loop with the application that entry hands over, the
//! loader installed as its reload hook.

use flui_view::dev_reload::DevReloadHook;

use super::{
    DevReloadFactory,
    hand_over::{self, EntryFailure, HandedRun},
};
use crate::app::LaunchError;

/// The run `hook`'s entry hands over, with `hook` installed as its reload hook.
///
/// # Errors
///
/// The `LaunchError` the entry's `run` refused its application with, or
/// [`LaunchError::NoApplication`] when the entry panicked (logged by the
/// hand-over) or never called `run`.
pub(crate) fn first_run(mut hook: impl DevReloadHook) -> Result<HandedRun, LaunchError> {
    let mut run = hand_over::run_entry(|| hook.run_entry()).map_err(|failure| match failure {
        EntryFailure::Launch(error) => error,
        EntryFailure::Panicked | EntryFailure::NoApplication => LaunchError::NoApplication,
    })?;
    // The hook that ran the entry holds the image it mapped, so the loop takes it and not another.
    run.config.dev_reload = Some(DevReloadFactory::of_one(hook));
    Ok(run)
}
