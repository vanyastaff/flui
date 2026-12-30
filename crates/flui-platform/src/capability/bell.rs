//! The desktop's bell, where ringing it takes the host's own connection
//! (ADR-0154 §9).
//!
//! X11 and Wayland ring through the window server, whose connection is the
//! host's. The provider of the system's sounds is a capability crate, so the
//! host hands it this and no type of the protocol.

use std::fmt;
use std::rc::Rc;

/// Rings the desktop's bell: a sound, a flash or nothing, as the user set the
/// desktop up.
///
/// Owner-local, cheap to clone.
#[derive(Clone)]
pub struct Bell(Rc<dyn Fn()>);

impl Bell {
    /// For a host: a bell that `ring` rings. It returns before the sound ends
    /// and logs a failure itself.
    #[must_use]
    pub fn new(ring: impl Fn() + 'static) -> Self {
        Self(Rc::new(ring))
    }

    /// Ring it once.
    pub fn ring(&self) {
        (self.0)();
    }
}

impl fmt::Debug for Bell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bell").finish_non_exhaustive()
    }
}
