//! When the frames of a presentation are, and what its window shows between them.

use std::rc::Rc;
use std::time::Duration;

use super::AnimationRegistry;

/// The times of a presentation's frames and of what its window shows between them, each since the
/// epoch of the presentation's clock, on which motion stated ahead of a frame is drawn
/// (ADR-0439 §3).
pub trait ScreenTime {
    /// When the frame under way is, or the last one; `None` where frames alone move stated motion, so
    /// that one stated for the time a frame is late is of no use.
    fn frame(&self) -> Option<Duration>;

    /// How far apart the window draws stated motion.
    fn interval(&self) -> Duration;

    /// The moment stated motion is shown at now, where the window draws it with no frame of the
    /// tree; `None` where it draws none.
    fn shown(&self) -> Option<Duration>;
}

impl AnimationRegistry {
    /// The times of the presentation this registry ticks for: those its
    /// [`AnimationRegistryDriver`](super::AnimationRegistryDriver) was given, or its parent's.
    /// `None` on a closed registry and where no presentation gave any.
    #[must_use]
    pub fn screen_time(&self) -> Option<Rc<dyn ScreenTime>> {
        let mut registry = Rc::clone(&self.inner);
        loop {
            let parent = {
                let inner = registry.borrow();
                if inner.closed {
                    return None;
                }
                if let Some(times) = &inner.screen_time {
                    return Some(Rc::clone(times));
                }
                inner.parent.as_ref().and_then(|seat| seat.owner.upgrade())
            };
            registry = parent?;
        }
    }

    /// See
    /// [`AnimationRegistryDriver::set_screen_time`](super::AnimationRegistryDriver::set_screen_time).
    pub(crate) fn set_screen_time(&self, times: Rc<dyn ScreenTime>) {
        let outgoing = self.inner.borrow_mut().screen_time.replace(times);
        drop(outgoing);
    }
}
