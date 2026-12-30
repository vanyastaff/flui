//! The Linux hosts' loops: Wayland's, over the compositor's connection
//! (`wayland`), and X11's, over the X server's (`x11`); and what both keep
//! of the session in the same shape: the Settings portal's preferences and the
//! sources of the host's notices.
//!
//! The session's sources are the preference and lifecycle features'
//! (`preferences::linux`, `lifecycle::linux`); a loop holds them through the
//! hooks here, which each host's table fills, and names no feature
//! (ADR-0151 §10).

#[cfg(linux_host)]
pub(crate) mod ready;
#[cfg(any(linux_host, all(test, unix)))]
pub(crate) mod single_instance;
#[cfg(any(wayland_host, test))]
pub(crate) mod wayland;
#[cfg(x11_host)]
pub(crate) mod x11;

#[cfg(linux_host)]
pub(crate) use session::{LinuxNotices, LinuxPreferences, PortalSlot, SessionLoop};

/// The earlier of two answers to "when next", either of which may be none.
#[cfg(linux_host)]
pub(crate) fn earlier<T: Ord>(first: Option<T>, second: Option<T>) -> Option<T> {
    match (first, second) {
        (Some(first), Some(second)) => Some(first.min(second)),
        (first, second) => first.or(second),
    }
}

/// `CLOCK_MONOTONIC` now, from its epoch: the clock an X server on this
/// machine and every compositor known stamp their events on.
#[cfg(linux_host)]
pub(crate) fn monotonic() -> std::time::Duration {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    std::time::Duration::new(
        u64::try_from(now.tv_sec).unwrap_or(0),
        u32::try_from(now.tv_nsec).unwrap_or(0),
    )
}

/// The longest double-click interval taken, in milliseconds: the longest Windows keeps
/// (`SetDoubleClickTime`), past the 2000 the settings of Plasma go up to.
#[cfg(linux_host)]
const LONGEST_DOUBLE_CLICK: u64 = 5_000;

/// The double-click interval of a desktop's setting of `millis`; none of zero or less, as no
/// second press could come in time, nor of one over [`LONGEST_DOUBLE_CLICK`]: a single tap
/// waits that long where a double one is listened for too.
#[cfg(linux_host)]
pub(crate) fn double_click_of(millis: i32) -> Option<std::time::Duration> {
    let millis = u64::try_from(millis).ok()?;
    (1..=LONGEST_DOUBLE_CLICK)
        .contains(&millis)
        .then(|| std::time::Duration::from_millis(millis))
}

#[cfg(linux_host)]
mod session {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, Weak};
    use std::time::Duration;

    use flui_platform::{Brightness, SessionEndAnswer, SessionEndPhase, SystemNotice};

    use crate::owner::sources::SystemPreferenceSource;

    /// The Settings portal's preferences as a Linux loop keeps them: the
    /// snapshot, and the colour scheme every window follows.
    pub(crate) trait LinuxPreferences: SystemPreferenceSource + Send + Sync {
        /// The colour scheme the portal reports.
        fn appearance(&self) -> Brightness;

        /// Whether the machine saves energy.
        fn saves_energy(&self) -> bool;

        /// How long the desktop lets a double click take, where it says.
        fn double_click_interval(&self) -> Option<Duration>;
    }

    /// A Linux loop as the sources of the host's notices reach it.
    pub(crate) trait SessionLoop {
        /// Report `notice` to the application, through the loop's notice
        /// channel.
        fn notice(&self, notice: SystemNotice);

        /// Ask the application about a phase of the session ending; with no
        /// handler bound the session goes on.
        fn session_end(&self, phase: SessionEndPhase) -> SessionEndAnswer;
    }

    /// The sources of the host's system notices (logind, the kernel's memory
    /// pressure) a Linux loop keeps.
    pub(crate) trait LinuxNotices: Send + Sync {
        /// Deliver what the sources queued since the loop's last turn, oldest
        /// first, to `owner`.
        fn deliver(&self, owner: &dyn SessionLoop);
    }

    /// The portal's source as the loop and its windows reach it: weakly,
    /// since the loop starts it as it runs and stops it as it ends.
    #[derive(Clone, Default)]
    pub(crate) struct PortalSlot(Rc<RefCell<Option<Weak<dyn LinuxPreferences>>>>);

    impl PortalSlot {
        /// The colour scheme the portal reports; light while it is not
        /// running. The Wayland host's windows ask it when they open.
        #[cfg(wayland_host)]
        pub(crate) fn appearance(&self) -> Brightness {
            self.source()
                .map_or(Brightness::Light, |source| source.appearance())
        }

        /// Whether the machine saves energy; not while the source is not
        /// running.
        #[cfg(wayland_host)]
        pub(crate) fn saves_energy(&self) -> bool {
            self.source().is_some_and(|source| source.saves_energy())
        }

        /// How long the desktop lets a double click take; none while the
        /// source is not running or names none.
        #[cfg(wayland_host)]
        pub(crate) fn double_click_interval(&self) -> Option<Duration> {
            self.source()?.double_click_interval()
        }

        /// The source, while the loop runs.
        pub(crate) fn source(&self) -> Option<Arc<dyn LinuxPreferences>> {
            self.0.borrow().as_ref().and_then(Weak::upgrade)
        }

        /// The loop started `source`, or stopped it with `None`.
        pub(crate) fn set(&self, source: Option<&Arc<dyn LinuxPreferences>>) {
            *self.0.borrow_mut() = source.map(Arc::downgrade);
        }
    }
}

/// A desktop's preferences for a test of a Linux host's windows.
#[cfg(all(test, linux_host))]
pub(crate) mod testing {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use flui_platform::{Brightness, SystemPreferences};

    use super::LinuxPreferences;
    use crate::PlatformError;
    use crate::owner::sources::SystemPreferenceSource;

    /// A desktop that names its double-click interval, in milliseconds, and nothing else.
    pub(crate) struct DoubleClickDesktop(AtomicU64);

    impl DoubleClickDesktop {
        pub(crate) const fn new(millis: u64) -> Self {
            Self(AtomicU64::new(millis))
        }

        /// The user sets another interval.
        #[cfg(wayland_host)]
        pub(crate) fn set(&self, millis: u64) {
            self.0.store(millis, Ordering::SeqCst);
        }
    }

    impl SystemPreferenceSource for DoubleClickDesktop {
        fn sample(&self) -> Result<SystemPreferences, PlatformError> {
            Ok(SystemPreferences::default())
        }

        fn delivered(&self, _: &SystemPreferences) {}
    }

    impl LinuxPreferences for DoubleClickDesktop {
        fn appearance(&self) -> Brightness {
            Brightness::Light
        }

        fn saves_energy(&self) -> bool {
            false
        }

        fn double_click_interval(&self) -> Option<Duration> {
            Some(Duration::from_millis(self.0.load(Ordering::SeqCst)))
        }
    }
}
