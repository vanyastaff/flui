//! Freeing what left the trees, once the frame is out (ADR-0541 §3).

use std::num::NonZeroUsize;
use std::time::Duration;

use flui_foundation::panic::{CaughtPanic, FirstPanic, catch};

use super::UiRuntime;
use crate::frame_failure::FrameFailureKind;
use crate::presentation::PresentationState;

/// How many values a portion destroys between two readings of its clock.
const VALUES_PER_READING: NonZeroUsize = NonZeroUsize::new(64).expect("BUG: 64 is not zero");

/// How many values may wait in one tree when an operation of its owner ends: a tree with more
/// frees down to it whatever the budget, so an application that removes faster than its turns
/// free slows down and does not grow.
const WAITING_BOUND: usize = 65_536;

/// How much of what left the trees one operation of a [`UiRuntime`] destroys (ADR-0541 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum FreeBudget {
    /// What the monotonic clock of the process lets through, read every 64 values: the first
    /// 64 are destroyed whatever it says.
    Time(Duration),
    /// So many elements and render objects.
    Values(NonZeroUsize),
}

impl FreeBudget {
    /// Everything that waits, for a host that hands out no turns between frames.
    pub const EVERYTHING: Self = Self::Values(NonZeroUsize::MAX);
}

impl Default for FreeBudget {
    /// 2 ms, a quarter of a frame at 120 Hz. While values wait, a window that animates pays it
    /// twice a frame: at the end of its pump and in the turn of the loop between two of them.
    fn default() -> Self {
        Self::Time(Duration::from_millis(2))
    }
}

/// What a portion of freeing left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "what waits is freed by another portion"]
#[expect(
    clippy::exhaustive_enums,
    reason = "a portion leaves something or nothing"
)]
pub enum Freed {
    /// No value waits any more.
    All,
    /// Values wait for another portion.
    Waiting,
}

/// The rest of one operation's [`FreeBudget`], which all trees of its runtime share.
enum Portion {
    Until {
        end: Option<web_time::Instant>,
        /// Whether a group was destroyed: the first is, whatever the clock says.
        began: bool,
    },
    Values(usize),
}

impl Portion {
    fn new(budget: FreeBudget) -> Self {
        match budget {
            FreeBudget::Time(span) => Self::Until {
                end: web_time::Instant::now().checked_add(span),
                began: false,
            },
            FreeBudget::Values(count) => Self::Values(count.get()),
        }
    }

    /// Frees out of one queue: `waiting` answers how many values it holds, `None` while its tree
    /// is on loan further up the stack, and `free` destroys
    /// up to a count of them and answers how many it destroyed. Answers whether any still wait.
    fn free(
        &mut self,
        waiting: impl Fn() -> Option<usize>,
        mut free: impl FnMut(NonZeroUsize) -> usize,
    ) -> bool {
        loop {
            let Some(held) = waiting() else {
                return true;
            };
            if held == 0 {
                return false;
            }
            let over = NonZeroUsize::new(held.saturating_sub(WAITING_BOUND));
            let group = match (over, &mut *self) {
                (Some(over), _) => over.min(VALUES_PER_READING),
                (None, Self::Until { end, began }) => {
                    if *began && end.is_some_and(|end| web_time::Instant::now() >= end) {
                        return true;
                    }
                    *began = true;
                    VALUES_PER_READING
                }
                (None, Self::Values(left)) => {
                    let Some(group) = NonZeroUsize::new(held.min(*left)) else {
                        return true;
                    };
                    group
                }
            };
            let freed = free(group);
            if over.is_none()
                && let Self::Values(left) = self
            {
                *left = left.saturating_sub(freed);
            }
            if freed == 0 {
                // The tree is on loan further up the stack.
                return true;
            }
        }
    }
}

impl UiRuntime {
    /// Sets how much each operation of this runtime destroys of what left its trees: every pump,
    /// every turn without a frame, and every [`free_retired`](Self::free_retired). 2 ms by
    /// default; a host that hands out no turns between frames takes
    /// [`FreeBudget::EVERYTHING`].
    pub fn set_free_budget(&self, budget: FreeBudget) {
        self.free_budget.set(budget);
    }

    /// Destroys a portion of the elements and render objects that left the trees of this
    /// runtime, with neither tree borrowed: those of the elements first, the newest first.
    /// Nothing else runs, and no frame is asked for.
    ///
    /// A destructor that panics keeps no other from running and fails no frame: the first in a
    /// presentation is reported against it, by the view or render object it came from, and the
    /// others are logged.
    ///
    /// The host calls it in a turn of its own, once the input that waits was delivered, while
    /// [`has_retired`](Self::has_retired) says so.
    pub fn free_retired(&mut self) -> Freed {
        self.free_portion(self.free_budget.get())
    }

    /// Whether elements or render objects that left a tree wait to be destroyed.
    /// A tree that is on loan further up the stack counts as one that holds some.
    #[must_use]
    pub fn has_retired(&self) -> bool {
        self.presentations.iter().any(|presentation| {
            (presentation.widgets().retired_count()).is_none_or(|count| count > 0)
                || presentation.pipeline().retired_count() > 0
        })
    }

    /// Destroys everything that waits, whatever the budget: memory is short.
    pub(super) fn free_all_retired(&self) {
        let _: Freed = self.free_portion(FreeBudget::EVERYTHING);
    }

    /// Ends a turn that ended with `outcome`: gives back what only its builds used and destroys a
    /// portion of what left the trees. `outcome` stays the first
    /// failure of the turn, and asks the host for its next turn while values wait.
    pub(super) fn free_retired_after<T>(
        &self,
        outcome: Result<T, CaughtPanic>,
    ) -> Result<T, CaughtPanic> {
        let freed = catch(|| {
            for presentation in self.presentations.iter() {
                presentation.widgets().end_frame_builds();
            }
            if self.free_portion(self.free_budget.get()) == Freed::Waiting
                && let Some(owner_turn) = &self.owner_turn
            {
                owner_turn();
            }
        });
        match (outcome, freed) {
            (Ok(_), Err(failure)) | (Err(failure), _) => Err(failure),
            (Ok(value), Ok(())) => Ok(value),
        }
    }

    fn free_portion(&self, budget: FreeBudget) -> Freed {
        let mut portion = Portion::new(budget);
        let waiting = self.enter(|ui_runtime| {
            let mut waiting = false;
            for presentation in ui_runtime.presentations.iter() {
                waiting |= ui_runtime.free_portion_of(presentation, &mut portion);
            }
            waiting
        });
        if waiting { Freed::Waiting } else { Freed::All }
    }

    /// Frees `portion` out of the trees of `presentation`, and answers whether any value of them
    /// still waits.
    fn free_portion_of(&self, presentation: &PresentationState, portion: &mut Portion) -> bool {
        let mut first = None;
        let waiting = presentation.free_retired(portion, &mut |destroyed, panic| {
            if first.is_none() {
                first = Some((destroyed, panic));
            } else {
                let detail = self.frame_failure_detail.get();
                let (message, internal_invariant) = detail.panic_text(panic.payload());
                let location = detail.panic_location(panic.location());
                // A subscriber is the application's: its panic stops no freeing.
                drop(catch(|| {
                    tracing::error!(
                        { flui_foundation::diagnostics::PRESENTATION_ID } =
                            presentation.id().as_u64(),
                        ui_runtime_id = self.id().as_u64(),
                        internal_invariant,
                        destroyed,
                        panic_message = %message,
                        panic_location = ?location,
                        "another destructor of a removed view or render object panicked"
                    );
                }));
            }
        });
        if let Some((destroyed, panic)) = first {
            self.report_destructor_panic(presentation, destroyed, &panic);
        }
        waiting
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
    /// Destroys everything that left the trees of a presentation that closes: the first panic
    /// goes on once all of it is destroyed.
    pub(crate) fn destroy_retired(&self) {
        let mut failure = FirstPanic::new();
        let _: bool = self.free_retired(
            &mut Portion::new(FreeBudget::EVERYTHING),
            &mut |_, panic| {
                failure.absorb(panic.into());
            },
        );
        failure.resume();
    }

    /// Frees `portion` out of the elements that left this presentation's tree, and then out of
    /// its render objects; answers whether any still wait. `on_panic` is given the type of the
    /// view, or the kind of the render object, whose destructor panicked, and the panic.
    fn free_retired(
        &self,
        portion: &mut Portion,
        on_panic: &mut dyn FnMut(&'static str, CaughtPanic),
    ) -> bool {
        let (widgets, pipeline) = (self.widgets(), self.pipeline());
        let elements = portion.free(
            || widgets.retired_count(),
            |count| widgets.free_retired(count, on_panic),
        );
        let nodes = portion.free(
            || Some(pipeline.retired_count()),
            |count| pipeline.free_retired(count, on_panic),
        );
        elements || nodes
    }
}
