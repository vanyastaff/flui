//! The panic of a frame that was drawn all the same, on its way to who reports it (ADR-0540 §5).

use std::any::Any;

use flui_foundation::panic::discard_payload;

/// The first panic that a slot's frames were drawn without what it came from, until someone who
/// reports it takes it.
///
/// Nothing else says there was one: the frame is shown. So one that is dropped with its panic
/// fails the engine's own test it is dropped in.
#[derive(Default)]
pub(crate) struct LeftOutPanic(Option<Box<dyn Any + Send>>);

impl LeftOutPanic {
    /// Holds `payload` unless an earlier one waits, and hands back the one not held, whose
    /// destructor is user code.
    #[must_use]
    pub(crate) fn hold(&mut self, payload: Box<dyn Any + Send>) -> Option<Box<dyn Any + Send>> {
        match &self.0 {
            None => self.0.replace(payload),
            Some(_) => Some(payload),
        }
    }

    #[must_use]
    pub(crate) fn take(&mut self) -> Option<Box<dyn Any + Send>> {
        self.0.take()
    }

    pub(crate) const fn is_held(&self) -> bool {
        self.0.is_some()
    }
}

impl std::fmt::Debug for LeftOutPanic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("LeftOutPanic")
            .field(&self.is_held())
            .finish()
    }
}

impl Drop for LeftOutPanic {
    fn drop(&mut self) {
        let Some(payload) = self.0.take() else {
            return;
        };
        #[cfg(test)]
        let text = flui_foundation::panic::payload_text(&*payload).map(str::to_owned);
        discard_payload(payload);
        #[cfg(test)]
        assert!(
            std::thread::panicking(),
            "a frame was shown without what panicked in it, and the test took no panic: {text:?}"
        );
    }
}
