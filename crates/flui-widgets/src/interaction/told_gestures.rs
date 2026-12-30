//! What a detector tells an audit of the gestures its recognizers take (ADR-0596 §3).

use std::fmt;
use std::rc::Rc;

use flui_interaction::gesture::PointerGestures;

/// Which of the gestures its recognizers take a detector answers for. A detector without one answers for all.
#[derive(Clone)]
pub(crate) enum ToldGestures {
    /// None: the path is the point of the gesture, for this reason.
    Essential(&'static str),
    /// None: this, elsewhere on the screen, does what they do.
    Elsewhere(&'static str),
    /// Those of the set the owner answers now: a recognizer stays mounted while its owner passes over it.
    Now(Rc<dyn Fn() -> PointerGestures>),
}

impl ToldGestures {
    /// What the detector answers for of `taken`.
    pub(crate) fn of(told: Option<&Self>, taken: PointerGestures) -> PointerGestures {
        match told {
            None => taken,
            Some(Self::Essential(_) | Self::Elsewhere(_)) => PointerGestures::NONE,
            Some(Self::Now(now)) => taken.intersection(now()),
        }
    }
}

impl fmt::Debug for ToldGestures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Essential(why) => f.debug_tuple("Essential").field(why).finish(),
            Self::Elsewhere(what) => f.debug_tuple("Elsewhere").field(what).finish(),
            Self::Now(_) => f.write_str("Now(..)"),
        }
    }
}
