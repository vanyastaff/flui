//! The native Linux hosts' tables: Wayland's and X11's (ADR-0151 §10, §11).
//!
//! Both fill the window, displays, accessibility, preference, lifecycle and
//! storage positions, and keep the session's sources (the Settings portal,
//! logind, the kernel's memory pressure) in the same shape
//! (`owner::linux`). Both fill the input position: Wayland with its seats'
//! input, X11 with XInput 2 and XKB. Wayland fills the clipboard and primary
//! selection positions with its seats' selections, X11 with the `CLIPBOARD`
//! and `PRIMARY` selections on a connection of its own. Wayland fills the
//! text position with its seats' `zwp_text_input_v3` and the drag position
//! with drops on its windows and the sessions they start through
//! `wl_data_device`; X11 fills the text position with IBus or Fcitx5 over
//! D-Bus, and XIM where neither answers, and the drag position with XDND
//! drops on its windows and the sessions they start. A desktop has no
//! haptics and no system bars.

use std::rc::Rc;
use std::sync::Arc;

use crate::accessibility::linux::UnixAccessibility;
use crate::error::PlatformError;
use crate::executor::NativeExecutor;
use crate::host::{Absent, Host, position};
use crate::lifecycle::linux::HostNoticeSource;
use crate::lifecycle::notice::SystemNotices;
use crate::owner::app_delivery::AppDelivery;
use crate::owner::linux::single_instance::FirstInstance;
use crate::owner::linux::{LinuxNotices, LinuxPreferences};
use crate::owner::notices::NoticeChannel;
use crate::owner::signal::OwnerSignal;
use crate::platform::HostPlatform;
use crate::preferences::linux::{PreferenceSource, SmoothingWish};
use crate::storage::UserDataDirs;
use crate::window::linux::class::AppClass;
use flui_foundation::AppId;

#[cfg(wayland_host)]
pub use wayland::WaylandPlatform;
#[cfg(x11_host)]
pub use x11::X11Platform;
// The host tables, for the parity table's check against their `Absent` positions.
#[cfg(all(test, wayland_host))]
pub(crate) use wayland::Wayland;
#[cfg(all(test, x11_host))]
pub(crate) use x11::X11;

/// The channel both hosts' notices take to the application.
fn system_notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel> {
    Rc::new(SystemNotices::new(Rc::clone(app)))
}

/// The Settings portal on the session bus, for both hosts.
fn portal(
    executor: &NativeExecutor,
    signal: &Arc<OwnerSignal>,
    smoothing: SmoothingWish,
) -> Arc<dyn LinuxPreferences> {
    PreferenceSource::new(executor, signal, smoothing)
}

/// logind on the system bus and the kernel's memory pressure, for both hosts.
fn session_notices(executor: &NativeExecutor, signal: &Arc<OwnerSignal>) -> Arc<dyn LinuxNotices> {
    Arc::new(HostNoticeSource::start(executor, signal))
}

#[cfg(wayland_host)]
mod wayland {
    use std::path::Path;
    use std::rc::Rc;
    use std::sync::Arc;

    use super::{
        Absent, AppClass, AppDelivery, AppId, FirstInstance, Host, HostPlatform, LinuxNotices,
        LinuxPreferences, NativeExecutor, NoticeChannel, OwnerSignal, PlatformError,
        UnixAccessibility, UserDataDirs, position,
    };
    use crate::clipboard::linux::wayland::SeatClipboard;
    use crate::display::linux::protocol::Environment;
    use crate::display::linux::wayland::WaylandDisplaySource;
    use crate::drag::linux::wayland::SeatDrag;
    use crate::input::linux::wayland::SeatInput;
    use crate::owner::linux::wayland::{
        LastInput, WaylandClipboard, WaylandDisplays, WaylandDrag, WaylandHost, WaylandInput,
        WaylandLoop,
    };
    use crate::text::linux::wayland::{SeatTexts, WaylandText};
    use crate::transfer::linux::wayland::DataDevices;
    use crate::window::linux::wayland::{WaylandWindow, WaylandWindows};

    /// The Wayland host's table.
    #[derive(Debug)]
    pub struct Wayland;

    impl Host for Wayland {
        const NAME: &'static str = "Wayland";

        type Loop = WaylandLoop;
        type Window = WaylandWindow;
        type Displays = WaylandLoop;
        type Input = WaylandLoop;
        type Text = WaylandText;
        type Accessibility = UnixAccessibility;
        type Clipboard = WaylandLoop;
        type PrimarySelection = WaylandLoop;
        type Drag = WaylandLoop;
        // A desktop compositor has no haptic hardware to drive.
        type Haptics = Absent<position::Haptics>;
        type Preferences = WaylandLoop;
        type Lifecycle = WaylandLoop;
        // A desktop window styles no system bars.
        type Chrome = Absent<position::Chrome>;
        type Storage = UserDataDirs;
    }

    impl WaylandHost for Wayland {
        fn launch_arguments() -> Vec<std::ffi::OsString> {
            crate::owner::launch_arguments::process_arguments()
        }

        fn displays(socket: &Path) -> Arc<dyn WaylandDisplays> {
            Arc::new(WaylandDisplaySource::at(socket))
        }

        /// The keyboards, pointers, touchscreens, tablet tools and touchpad
        /// pinches of every seat, with the cursor each window shows, and the
        /// text inputs that reach each window's text.
        fn input(last_input: LastInput) -> Rc<dyn WaylandInput> {
            Rc::new(SeatInput::new(last_input, Rc::new(SeatTexts::new())))
        }

        /// The seats' selection, through `wl_data_device`.
        fn clipboard(last_input: LastInput, devices: DataDevices) -> Rc<dyn WaylandClipboard> {
            Rc::new(SeatClipboard::new(last_input, devices))
        }

        /// Drops on the windows, which the seats' data devices hear, and the
        /// sessions the windows start from them.
        fn drag(
            devices: DataDevices,
            last_input: LastInput,
            wake: Box<dyn Fn() + Send + Sync>,
        ) -> Rc<dyn WaylandDrag> {
            SeatDrag::new(&devices, last_input, wake)
        }

        fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel> {
            super::system_notices(app)
        }

        fn preferences(
            executor: &NativeExecutor,
            signal: &Arc<OwnerSignal>,
        ) -> Arc<dyn LinuxPreferences> {
            super::portal(executor, signal, super::SmoothingWish::Portal)
        }

        fn host_notices(
            executor: &NativeExecutor,
            signal: &Arc<OwnerSignal>,
        ) -> Arc<dyn LinuxNotices> {
            super::session_notices(executor, signal)
        }
    }

    /// The native Wayland platform: windows on the compositor `WAYLAND_DISPLAY`
    /// names, over libwayland.
    pub type WaylandPlatform = HostPlatform<Wayland>;

    impl HostPlatform<Wayland> {
        /// Connect to the compositor whose socket `WAYLAND_DISPLAY` names, the
        /// one the display source reads too. The calling thread owns the
        /// platform: it opens the windows and runs the loop.
        ///
        /// # Errors
        /// [`PlatformError::Init`] when `WAYLAND_DISPLAY` names no socket, no
        /// compositor answers on it, libwayland cannot be loaded, or the
        /// compositor lacks the globals a window needs.
        pub fn try_new() -> Result<Self, PlatformError> {
            Self::try_new_with(NativeExecutor::own(), None, None)
        }

        /// [`try_new`](Self::try_new) for the application identified by
        /// `app_id`, which every window carries as its class and app id (the
        /// platform [`CurrentHost::start_with`](crate::CurrentHost::start_with)
        /// starts with `Some(app_id)`, kept concrete for a test that turns its
        /// loop by hand; an application starts the host through `start_with`).
        ///
        /// # Errors
        /// As [`try_new`](Self::try_new).
        #[cfg(feature = "testing")]
        #[doc(hidden)]
        pub fn try_new_for(app_id: &AppId) -> Result<Self, PlatformError> {
            Self::try_new_with(NativeExecutor::own(), None, Some(app_id))
        }

        /// [`try_new`](Self::try_new) on the compositor at `socket`, which
        /// the windows and the display source both connect to, whatever the
        /// environment names: a test's own compositor
        /// (`testing::wayland_compositor`).
        ///
        /// # Errors
        /// As [`try_new`](Self::try_new).
        #[cfg(feature = "testing")]
        #[doc(hidden)]
        pub fn try_new_at(socket: &Path) -> Result<Self, PlatformError> {
            Self::try_new_on(socket, NativeExecutor::own(), None, None)
        }

        /// [`try_new`](Self::try_new) on `executor`'s runtime, its windows
        /// carrying `app_id` as their app id, as
        /// [`CurrentHost::start_with`](crate::CurrentHost::start_with) starts it.
        pub(crate) fn try_new_with(
            executor: NativeExecutor,
            instance: Option<FirstInstance>,
            app_id: Option<&AppId>,
        ) -> Result<Self, PlatformError> {
            let socket = Environment::current()
                .wayland_socket_path()
                .ok_or_else(|| PlatformError::Init {
                    message: "Wayland: WAYLAND_DISPLAY names no socket (a bare name needs \
                              XDG_RUNTIME_DIR)"
                        .to_owned(),
                })?;
            Self::try_new_on(&socket, executor, instance, app_id)
        }

        /// The platform on the compositor at `socket`.
        fn try_new_on(
            socket: &Path,
            executor: NativeExecutor,
            instance: Option<FirstInstance>,
            app_id: Option<&AppId>,
        ) -> Result<Self, PlatformError> {
            let class = AppClass::current(app_id);
            Self::try_from_parts(
                |positions| WaylandWindows::new(positions, class),
                |_| WaylandLoop::try_new::<Wayland>(socket, executor, instance),
            )
        }
    }
}

#[cfg(x11_host)]
mod x11 {
    use std::rc::Rc;
    use std::sync::Arc;

    use super::{
        Absent, AppClass, AppDelivery, AppId, FirstInstance, Host, HostPlatform, LinuxNotices,
        LinuxPreferences, NativeExecutor, NoticeChannel, OwnerSignal, PlatformError,
        UnixAccessibility, UserDataDirs, position,
    };
    use crate::clipboard::linux::x11::X11Clipboard;
    use crate::display::linux::protocol::Environment;
    use crate::display::linux::source::LinuxDisplays;
    use crate::drag::linux::x11::X11Drag;
    use crate::input::linux::x11::X11Input;
    use crate::owner::linux::x11::{
        Doorbell, DriverConnection, HostDisplays, LoopClipboard, LoopDrag, LoopInput, LoopSettings,
        LoopText, PeerWindows, X11Connection, X11Host, X11Loop,
    };
    use crate::preferences::linux::xsettings::ScreenSettings;
    use crate::text::linux::x11::{X11Ime, X11Text};
    use crate::window::linux::x11::{WindowAtoms, X11Window, X11Windows};

    /// The X11 host's table.
    #[derive(Debug)]
    pub struct X11;

    impl Host for X11 {
        const NAME: &'static str = "X11";

        type Loop = X11Loop;
        type Window = X11Window;
        type Displays = X11Loop;
        type Input = X11Loop;
        type Text = X11Text;
        type Accessibility = UnixAccessibility;
        type Clipboard = X11Loop;
        type PrimarySelection = X11Loop;
        type Drag = X11Loop;
        // A desktop has no haptic hardware to drive.
        type Haptics = Absent<position::Haptics>;
        type Preferences = X11Loop;
        type Lifecycle = X11Loop;
        // A desktop window styles no system bars.
        type Chrome = Absent<position::Chrome>;
        type Storage = UserDataDirs;
    }

    impl X11Host for X11 {
        fn launch_arguments() -> Vec<std::ffi::OsString> {
            crate::owner::launch_arguments::process_arguments()
        }

        /// The X server's outputs, through RandR on a connection of their own.
        fn displays() -> Arc<dyn HostDisplays> {
            LinuxDisplays::new(Environment::current())
        }

        fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel> {
            super::system_notices(app)
        }

        fn preferences(
            executor: &NativeExecutor,
            signal: &Arc<OwnerSignal>,
        ) -> Arc<dyn LinuxPreferences> {
            super::portal(executor, signal, super::SmoothingWish::Resources)
        }

        fn settings(peers: &Rc<PeerWindows>) -> Rc<dyn LoopSettings> {
            ScreenSettings::watch(peers)
        }

        fn host_notices(
            executor: &NativeExecutor,
            signal: &Arc<OwnerSignal>,
        ) -> Arc<dyn LinuxNotices> {
            super::session_notices(executor, signal)
        }

        /// XInput 2's pointers, XKB's keyboard and the cursor theme, on the
        /// platform's connection.
        fn input(connection: &Arc<X11Connection>, text: Rc<dyn LoopText>) -> Rc<dyn LoopInput> {
            X11Input::new(connection, text)
        }

        /// The session's input method (IBus or Fcitx5) over D-Bus, reached on
        /// the background executor.
        fn text(
            connection: &Arc<X11Connection>,
            executor: &NativeExecutor,
            doorbell: &Doorbell,
        ) -> Rc<dyn LoopText> {
            X11Ime::start(connection, executor, doorbell)
        }

        /// The `CLIPBOARD` and `PRIMARY` selections on a connection and a
        /// thread of their own, which ring the loop's doorbell when the
        /// application's primary selection is asked for.
        fn clipboard(doorbell: &Doorbell) -> Result<Rc<dyn LoopClipboard>, PlatformError> {
            let doorbell = doorbell.clone();
            let wake = move || {
                if let Err(error) = doorbell.ring() {
                    tracing::error!(%error, "the X11 clipboard cannot wake the loop");
                }
            };
            Ok(Rc::new(X11Clipboard::start(Box::new(wake))?))
        }

        /// XDND drops on the windows, on the platform's connection, hearing
        /// peers' windows through the table the windows and the loop share.
        fn drag(
            peers: &Rc<PeerWindows>,
            doorbell: &Doorbell,
        ) -> Result<Rc<dyn LoopDrag>, PlatformError> {
            let doorbell = doorbell.clone();
            let wake = Box::new(move || {
                if let Err(error) = doorbell.ring() {
                    tracing::debug!(%error, "cannot wake the X11 loop for a drop's transfer");
                }
            });
            Ok(X11Drag::try_new(peers, wake)?)
        }
    }

    /// The native X11 platform: windows on one connection to the X server
    /// named by `DISPLAY`, read by a loop on the thread that builds it, with
    /// the server's displays, the AT-SPI bridge, the Settings portal and the
    /// host's notices.
    ///
    /// Built and run on one thread, which owns its windows. `current_platform`
    /// picks it in an X11 session.
    pub type X11Platform = HostPlatform<X11>;

    impl HostPlatform<X11> {
        /// Connect to the X server and build the platform on the calling
        /// thread.
        ///
        /// # Errors
        /// [`PlatformError::Init`] when libxcb cannot be loaded, no X server
        /// answers, or the loop's wake descriptor cannot be made.
        pub fn try_new() -> Result<Self, PlatformError> {
            Self::try_new_with(NativeExecutor::own(), None, None)
        }

        /// [`try_new`](Self::try_new) for the application identified by
        /// `app_id`, which every window carries as its class and app id (the
        /// platform [`CurrentHost::start_with`](crate::CurrentHost::start_with)
        /// starts with `Some(app_id)`, kept concrete for a test that turns its
        /// loop by hand; an application starts the host through `start_with`).
        ///
        /// # Errors
        /// As [`try_new`](Self::try_new).
        #[cfg(feature = "testing")]
        #[doc(hidden)]
        pub fn try_new_for(app_id: &AppId) -> Result<Self, PlatformError> {
            Self::try_new_with(NativeExecutor::own(), None, Some(app_id))
        }

        /// [`try_new`](Self::try_new) on `executor`'s runtime, its windows
        /// carrying `app_id` as their class, as
        /// [`CurrentHost::start_with`](crate::CurrentHost::start_with) starts it.
        pub(crate) fn try_new_with(
            executor: NativeExecutor,
            instance: Option<FirstInstance>,
            app_id: Option<&AppId>,
        ) -> Result<Self, PlatformError> {
            let connection = X11Connection::connect()?;
            let driver = DriverConnection::connect(Arc::clone(&connection))?;
            let atoms = WindowAtoms::intern(&connection)?;
            // One table of peers' windows for the windows, the drag, the screen's settings and the
            // loop, so the events selected on a peer's window are what every
            // feature asked of it.
            let peers = PeerWindows::new(connection);
            let class = AppClass::current(app_id);
            let session = executor.clone();
            Self::try_from_parts(
                |positions| X11Windows::new(positions, peers, driver, atoms, class, session),
                |windows| X11Loop::try_new::<X11>(Rc::clone(windows) as _, executor, instance),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use std::any::TypeId;

    use crate::accessibility::linux::UnixAccessibility;
    use crate::host::Host;

    /// Every native Linux window hands out the AT-SPI bridge, with no feature
    /// of its own (ADR-0151 §15): each table names the adapter, not `Absent`,
    /// so a window a screen reader cannot see does not compile into a host.
    #[test]
    fn linux_windows_hand_out_the_at_spi_bridge() {
        #[cfg(wayland_host)]
        assert_eq!(
            TypeId::of::<<super::wayland::Wayland as Host>::Accessibility>(),
            TypeId::of::<UnixAccessibility>()
        );
        #[cfg(x11_host)]
        assert_eq!(
            TypeId::of::<<super::x11::X11 as Host>::Accessibility>(),
            TypeId::of::<UnixAccessibility>()
        );
    }
}
