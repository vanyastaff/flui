//! Freeing what left the trees, once the frame is out (ADR-0541 §3).

use std::num::NonZeroUsize;

use flui_foundation::panic::{CaughtPanic, FirstPanic, catch};

use super::UiRuntime;
use crate::frame_failure::FrameFailureKind;
use crate::presentation::PresentationState;

impl UiRuntime {
    /// [`Self::free_retired`] at the end of a turn that ended with `outcome`, which stays the
    /// first failure of the turn.
    pub(super) fn free_retired_after<T>(
        &self,
        outcome: Result<T, CaughtPanic>,
    ) -> Result<T, CaughtPanic> {
        match (outcome, catch(|| self.free_retired())) {
            (Ok(_), Err(failure)) | (Err(failure), _) => Err(failure),
            (Ok(value), Ok(())) => Ok(value),
        }
    }

    /// Frees every element and render object that left a tree of this runtime, with neither
    /// tree borrowed.
    ///
    /// A destructor that panics keeps no other from running and fails no frame: the first in a
    /// presentation is reported against it, by the view or render object it came from, and the
    /// others are logged.
    fn free_retired(&self) {
        self.enter(|ui_runtime| {
            for presentation in ui_runtime.presentations.iter() {
                let mut first = None;
                presentation.free_retired(&mut |destroyed, panic| {
                    if first.is_none() {
                        first = Some((destroyed, panic));
                    } else {
                        let detail = ui_runtime.frame_failure_detail.get();
                        let (message, _) = detail.panic_text(panic.payload());
                        let location = detail.panic_location(panic.location());
                        // A subscriber is the application's: its panic stops no freeing.
                        drop(catch(|| {
                            tracing::error!(
                                destroyed,
                                panic_message = %message,
                                panic_location = ?location,
                                "another destructor of a removed view or render object panicked"
                            );
                        }));
                    }
                });
                if let Some((destroyed, panic)) = first {
                    ui_runtime.report_destructor_panic(presentation, destroyed, &panic);
                }
            }
        });
    }

    fn report_destructor_panic(
        &self,
        presentation: &PresentationState,
        destroyed: &'static str,
        panic: &CaughtPanic,
    ) {
        let detail = self.frame_failure_detail.get();
        let (message, internal_invariant) = detail.panic_text(panic.payload());
        self.report_frame_failure(
            presentation,
            FrameFailureKind::DestructorPanic {
                destroyed,
                message,
                internal_invariant,
                panic_location: detail.panic_location(panic.location()),
            },
        );
    }
}

impl PresentationState {
    /// [`Self::free_retired`] for a presentation that closes: the first panic goes on once
    /// everything is destroyed.
    pub(crate) fn destroy_retired(&self) {
        let mut failure = FirstPanic::new();
        self.free_retired(&mut |_, panic| failure.absorb(panic.into()));
        failure.resume();
    }

    /// Frees every element and then every render object that left this presentation's trees.
    /// `on_panic` is given the type of the view, or the kind of the render object, whose
    /// destructor panicked, and the panic.
    pub(crate) fn free_retired(&self, on_panic: &mut dyn FnMut(&'static str, CaughtPanic)) {
        self.widgets().free_retired(NonZeroUsize::MAX, on_panic);
        self.pipeline().free_retired(NonZeroUsize::MAX, on_panic);
    }
}
