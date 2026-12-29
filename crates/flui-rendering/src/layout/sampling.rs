//! One reading of the animations a node listens to.

use flui_foundation::panic::FirstPanic;

use crate::RenderUpdateImpact;

/// One reading of the animations a node listens to
/// ([`RenderObject::sample_animations`](crate::traits::RenderObject::sample_animations)): whether a
/// layout is still to come in this frame, and what the reading ran into.
///
/// Once the frame has laid out, a value whose change marks a layout is left where it is: the paint
/// would draw it over a layout made with the last one, and a body that runs twice in a pass would
/// see two values. The node then keeps its mark, and the value is read before the next layout.
#[derive(Debug)]
pub struct Sampling {
    laid_out: bool,
    postponed: bool,
    pub(super) failure: FirstPanic,
}

impl Sampling {
    /// A reading before a layout, which every change is served by.
    #[must_use]
    pub fn before_layout() -> Self {
        Self {
            laid_out: false,
            postponed: false,
            failure: FirstPanic::new(),
        }
    }

    /// A reading between the phases of a frame that has laid out.
    #[must_use]
    pub fn after_layout() -> Self {
        Self {
            laid_out: true,
            ..Self::before_layout()
        }
    }

    /// Whether a change that marks `impact` waits for the next layout. One that does is not to be
    /// taken over.
    #[must_use]
    pub fn postpones(&mut self, impact: RenderUpdateImpact) -> bool {
        let waits = self.laid_out && impact.needs_layout();
        self.postponed |= waits;
        waits
    }

    /// Whether some change was left for the next layout.
    #[must_use]
    pub const fn has_postponed(&self) -> bool {
        self.postponed
    }

    /// Where application code run by the reading leaves its panic, for [`finish`](Self::finish) to
    /// raise.
    #[doc(hidden)]
    pub const fn failure(&mut self) -> &mut FirstPanic {
        &mut self.failure
    }

    /// Raises the first panic of the animations read, once all of them were.
    ///
    /// # Panics
    ///
    /// With that panic.
    pub fn finish(self) {
        self.failure.resume();
    }
}
