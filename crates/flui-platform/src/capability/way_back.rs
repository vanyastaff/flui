//! How the user gets back to an application that shows no window (ADR-0534 §9, §12).
//!
//! A service that keeps the application within reach, an icon beside the clock,
//! holds a [`Reachable`] while it does. Once none is left and no window is shown,
//! the host shows one. And where the user chooses something there, the desktop lets
//! the application bring a window to the front for it, once.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use flui_foundation::sync::CrossThreadMutex;
use web_time::Instant;

/// What a desktop gives a program for one of its windows to come to the front.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ForwardToken {
    /// A token of `xdg_activation_v1`.
    Activation(String),
    /// The time of the user's press on the X server's clock.
    X11Time(u32),
}

/// The ways back to one application, shared by its services and its host.
///
/// Owner-local, cheap to clone.
#[derive(Clone, Default)]
pub struct WayBack {
    ways: Arc<Ways>,
    forward: Rc<RefCell<Option<(ForwardToken, Instant)>>>,
}

/// What the host does once a way back opened or closed.
type Changed = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Ways {
    open: AtomicUsize,
    /// A service offered one in this run.
    offered: AtomicBool,
    changed: CrossThreadMutex<Option<Changed>>,
}

impl Ways {
    fn tell(&self) {
        let changed = self.changed.lock().clone();
        if let Some(changed) = changed {
            changed();
        }
    }
}

impl WayBack {
    /// A way back that a service will open once it is there. From now on the host
    /// watches that the application stays within reach.
    pub fn reachable(&self) -> Reachable {
        self.ways.offered.store(true, Ordering::Release);
        Reachable {
            ways: Arc::clone(&self.ways),
            is_open: AtomicBool::new(false),
        }
    }

    /// The user asked the application for something outside its windows: the next
    /// window it brings to the front until `until` comes with `token`. It takes the
    /// place of one not spent.
    pub fn may_come_forward(&self, token: ForwardToken, until: Instant) {
        drop(self.forward.replace(Some((token, until))));
    }

    /// For the host: the right a window comes to the front with at `now`, spent by
    /// this.
    #[must_use]
    pub fn take_forward(&self, now: Instant) -> Option<ForwardToken> {
        let (token, until) = self.forward.take()?;
        (now < until).then_some(token)
    }

    /// For the host, as its run begins: call `changed`, on any thread, each time
    /// [`is_lost`](Self::is_lost) may answer something else. What a run before
    /// offered is forgotten.
    pub fn watch(&self, changed: impl Fn() + Send + Sync + 'static) {
        self.ways.offered.store(false, Ordering::Release);
        let before = self.ways.changed.lock().replace(Arc::new(changed));
        drop(before);
    }

    /// For the host: a service was to keep the application within reach in this run,
    /// whether or not one does now.
    #[must_use]
    pub fn was_offered(&self) -> bool {
        self.ways.offered.load(Ordering::Acquire)
    }

    /// For the host: a service was to keep the application within reach, and none
    /// does now.
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.was_offered() && self.ways.open.load(Ordering::Acquire) == 0
    }
}

impl fmt::Debug for WayBack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WayBack")
            .field("open", &self.ways.open.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

/// One way back to the application, closed as it is made and as it is dropped.
#[must_use = "a way back closes as this is dropped"]
pub struct Reachable {
    ways: Arc<Ways>,
    is_open: AtomicBool,
}

impl Reachable {
    /// The user can reach the application by it now, or no longer.
    pub fn set(&self, is_open: bool) {
        if self.is_open.swap(is_open, Ordering::AcqRel) == is_open {
            return;
        }
        if is_open {
            self.ways.open.fetch_add(1, Ordering::AcqRel);
        } else {
            self.ways.open.fetch_sub(1, Ordering::AcqRel);
        }
        self.ways.tell();
    }
}

impl Drop for Reachable {
    fn drop(&mut self) {
        if *self.is_open.get_mut() {
            self.set(false);
        } else {
            // It never opened, or closed before: the host may have waited for it.
            self.ways.tell();
        }
    }
}

impl fmt::Debug for Reachable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reachable")
            .field("is_open", &self.is_open.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}
