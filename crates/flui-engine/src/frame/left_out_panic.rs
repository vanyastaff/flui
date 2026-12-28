//! The panic of a frame that was drawn all the same, on its way to who reports it (ADR-0540 §5).

use flui_foundation::panic::CaughtPanic;

/// The first panic that a slot's frames were drawn without what it came from, until someone who
/// reports it takes it.
///
/// Nothing else says there was one: the frame is shown. So one that is dropped with its panic
/// fails the engine's own test it is dropped in.
#[derive(Debug, Default)]
pub(crate) struct LeftOutPanic(Option<CaughtPanic>);

impl LeftOutPanic {
    /// Holds `caught` unless an earlier one waits, and hands back the one not held, whose
    /// destructor is user code.
    #[must_use]
    pub(crate) fn hold(&mut self, caught: CaughtPanic) -> Option<CaughtPanic> {
        match &self.0 {
            None => self.0.replace(caught),
            Some(_) => Some(caught),
        }
    }

    #[must_use]
    pub(crate) fn take(&mut self) -> Option<CaughtPanic> {
        self.0.take()
    }

    pub(crate) const fn is_held(&self) -> bool {
        self.0.is_some()
    }
}

#[cfg(test)]
impl Drop for LeftOutPanic {
    fn drop(&mut self) {
        let Some(caught) = self.0.take() else {
            return;
        };
        let text = caught.text().map(str::to_owned);
        drop(caught);
        assert!(
            std::thread::panicking(),
            "a frame was shown without what panicked in it, and the test took no panic: {text:?}"
        );
    }
}
