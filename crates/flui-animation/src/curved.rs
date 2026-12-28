//! `CurvedAnimation` - applies easing curves to animations.

use crate::animation::{Animation, ParentLinks, Retirement, Terminal};
use crate::curve::Curve;
use crate::status::AnimationStatus;
use flui_foundation::{Listenable, ListenerCallback};
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

/// Which way the parent's run went in, which picks the curve.
///
/// Reads only the reported `AnimationStatus`: no separate "is a ticker literally running" check.
#[derive(Clone, Copy)]
struct RunDirection {
    /// Whether the last run entered in reverse. It outlasts the run: a parent that comes to rest
    /// between its bounds keeps its value, so the curve over it stays too.
    reverse: bool,
    /// Whether that run goes on. The first running status of the next one picks again.
    running: bool,
}

impl RunDirection {
    const FORWARD: Self = Self {
        reverse: false,
        running: false,
    };

    /// The direction once the parent reports `status`. The constructor's seed and the status
    /// listener share it, so both apply one rule.
    fn after(self, status: AnimationStatus) -> Self {
        match status {
            AnimationStatus::ReverseSettled | AnimationStatus::ForwardSettled => Self {
                running: false,
                ..self
            },
            // A flip within a run (or a directional report from `set_value` that isn't a fresh
            // run) keeps the entry curve.
            AnimationStatus::Forward | AnimationStatus::Reverse if self.running => self,
            AnimationStatus::Forward | AnimationStatus::Reverse => Self {
                reverse: status == AnimationStatus::Reverse,
                running: true,
            },
        }
    }
}

/// An animation that applies a curve to another animation.
///
/// Takes an `Animation<f64>` (typically an `AnimationController`) and applies
/// an easing curve to transform the linear 0.0..1.0 progression into a
/// non-linear progression.
///
/// # Examples
///
/// ```
/// use flui_animation::{AnimationController, CurvedAnimation};
/// use flui_animation::curves;
/// use std::rc::Rc;
/// use std::time::Duration;
///
/// let controller = Rc::new(AnimationController::builder(Duration::from_millis(300)).build());
///
/// let curved = CurvedAnimation::new(controller, curves::EASE_IN_OUT);
/// ```
#[derive(Clone)]
pub struct CurvedAnimation<C: Curve> {
    curve: Terminal<C>,
    reverse_curve: Option<Terminal<C>>,
    links: Terminal<Rc<ParentLinks>>,
    run: Rc<Cell<RunDirection>>,
}

impl<C: Curve> Drop for CurvedAnimation<C> {
    fn drop(&mut self) {
        let mut retirement = Retirement::new();
        self.links.inherit_failure(&mut retirement.scope());
        let links = self.links.withdraw();
        let curve = self.curve.withdraw();
        let reverse = self.reverse_curve.take();
        // curves belong to each value clone; parent subscriptions belong to the
        // shared links allocation and remain installed until its final drop.
        retirement.run(|| drop(links.into_inner()));
        retirement.retire(curve);
        retirement.retire(reverse);
        retirement.finish();
    }
}

impl<C: Curve> CurvedAnimation<C> {
    /// Create a new curved animation.
    ///
    /// # Arguments
    ///
    /// * `parent` - The parent animation (typically 0.0 to 1.0)
    /// * `curve` - The curve to apply
    #[must_use]
    pub fn new(parent: Rc<dyn Animation<f64>>, curve: C) -> Self {
        let parent = Terminal::new(parent);
        let curve = Terminal::new(curve);
        let run = Rc::new(Cell::new(RunDirection::FORWARD.after(parent.status())));
        let weak_run = Rc::downgrade(&run);
        let links = ParentLinks::new(parent.into_inner(), move |status| {
            if let Some(run) = weak_run.upgrade() {
                run.set(run.get().after(status));
            }
            status
        });
        Self {
            curve,
            reverse_curve: None,
            links: Terminal::new(links),
            run,
        }
    }

    /// Set a different curve for reverse animation.
    #[must_use]
    pub fn reverse_curve(mut self, reverse_curve: C) -> Self {
        let old = self.reverse_curve.replace(Terminal::new(reverse_curve));
        drop(old);
        self
    }

    /// Get the current curve being used (respects reverse).
    ///
    /// The direction the last run entered in decides, while it runs (so a mid-run direction flip
    /// keeps the entry curve) and after it (so the value a stopped run rests at does not jump).
    #[inline]
    fn current_curve(&self) -> &C {
        match &self.reverse_curve {
            Some(reverse_curve) if self.run.get().reverse => reverse_curve,
            _ => &self.curve,
        }
    }
}

impl<C: Curve + 'static> Animation<f64> for CurvedAnimation<C> {
    #[inline]
    fn value(&self) -> f64 {
        let t = self.links.parent.value();
        let curve = self.current_curve();
        curve.transform(t)
    }

    #[inline]
    fn status(&self) -> AnimationStatus {
        self.links.parent.status()
    }

    fn is_animating(&self) -> bool {
        self.links.parent.is_animating()
    }

    fn listen_status_with_recovery(
        &self,
        observer: crate::StatusObserver,
    ) -> flui_foundation::Subscription {
        self.links.listen_status_with_recovery(observer)
    }
}

impl<C: Curve> Listenable for CurvedAnimation<C> {
    fn listen(&self, listener: ListenerCallback) -> flui_foundation::Subscription {
        self.links.channels.listen(listener)
    }
    fn listen_with_recovery(
        &self,
        relay: flui_foundation::ListenerObserver,
    ) -> flui_foundation::Subscription {
        self.links.channels.listen_with_recovery(relay)
    }
}

impl<C: Curve> fmt::Debug for CurvedAnimation<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CurvedAnimation")
            .field("parent", &self.links.parent)
            .field("has_reverse_curve", &self.reverse_curve.is_some())
            .finish_non_exhaustive()
    }
}
