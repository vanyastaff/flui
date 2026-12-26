//! Freeing what left the trees, once the frame is out (ADR-0541 §3).

use std::any::Any;
use std::num::NonZeroUsize;

use flui_foundation::PresentationId;
use flui_foundation::panic::{FirstPanic, discard_payload};

use super::UiRuntime;
use crate::presentation::PresentationState;

impl UiRuntime {
    /// Runs `operation`, one that can take elements out of a tree, and then frees what it took out,
    /// whatever its outcome. A panic of `operation` goes on after that.
    pub(super) fn then_free_retired<T>(&mut self, operation: impl FnOnce(&mut Self) -> T) -> T {
        let mut failure = FirstPanic::new();
        let result = failure.contain(|| operation(self));
        failure.contain(|| self.free_retired());
        failure.resume();
        result.expect("BUG: an operation that did not finish holds its panic")
    }

    /// Frees every element and render object that left a tree of this runtime, with neither
    /// tree borrowed.
    ///
    /// A destructor that panics keeps no other from running and fails no frame: the first in a
    /// presentation is reported against it, by the view or render object it came from.
    fn free_retired(&self) {
        self.enter(|ui_runtime| {
            for presentation in ui_runtime.presentations.iter() {
                let mut first = None;
                presentation.free_retired(&mut |owner, payload| {
                    if first.is_none() {
                        first = Some((owner, payload));
                    } else {
                        discard_payload(payload);
                    }
                });
                if let Some((owner, payload)) = first {
                    ui_runtime.report_late_destructor(presentation.id(), owner, payload);
                }
            }
        });
    }

    fn report_late_destructor(
        &self,
        presentation_id: PresentationId,
        owner: &'static str,
        payload: Box<dyn Any + Send>,
    ) {
        self.report_contained(
            flui_foundation::PresentationAddress {
                ui_runtime_id: self.id,
                presentation_id,
            },
            Some(owner),
            &*payload,
        );
        discard_payload(payload);
    }
}

impl PresentationState {
    /// [`Self::free_retired`] for a presentation that closes: the first panic goes on once
    /// everything is destroyed.
    pub(crate) fn destroy_retired(&self) {
        let mut failure = FirstPanic::new();
        self.free_retired(&mut |_, payload| failure.record(payload));
        failure.resume();
    }

    /// Frees every element and then every render object that left this presentation's trees.
    /// `on_panic` is given the type of the view, or the kind of the render object, whose
    /// destructor panicked, and the payload.
    pub(crate) fn free_retired(
        &self,
        on_panic: &mut dyn FnMut(&'static str, Box<dyn Any + Send>),
    ) {
        self.widgets().free_retired(NonZeroUsize::MAX, on_panic);
        self.pipeline().free_retired(NonZeroUsize::MAX, on_panic);
    }
}
