//! The Windows host: Win32 windows, OLE drag and drop, TSF text input and the
//! Win32 message loop.

use std::rc::Rc;
use std::sync::Arc;

use crate::accessibility::windows::{UiaWindows, WindowsAccessibility};
use crate::clipboard::windows::WindowsClipboard;
use crate::display::windows::{DisplayBroadcasts, WindowsDisplays};
use crate::drag::windows::{DropTargetRegistration, OleTransfer};
use crate::error::PlatformError;
use crate::haptics::windows::{HapticWorker, WindowsHaptics};
use crate::host::{Absent, Host, position};
use crate::input::windows::InputWindows;
use crate::lifecycle::notice::SystemNotices;
use crate::lifecycle::windows::{HostEvents, SessionWindows};
use crate::owner::app_delivery::AppDelivery;
use crate::owner::notices::NoticeChannel;
use crate::owner::windows::broadcast::Subscriber;
use crate::owner::windows::control::{OwnerLifecycle, OwnerObjects, OwnerPreferences, OwnerSeeds};
use crate::owner::windows::single_instance::FirstInstance;
use crate::owner::windows::{
    HostDisplays, HostDrag, WindowClass, WindowHooks, WindowMessages, WindowsHost, WindowsLoop,
};
use crate::platform::HostPlatform;
use crate::preferences::windows::preference_source_with;
use crate::storage::UserDataDirs;
use crate::text::windows::Tsf;
use crate::version::gate::windows::WindowsBuild;
use crate::window::windows::proc::WindowProc;
use crate::window::windows::{CloakWatch, OcclusionWatch, WindowSet, WindowsWindow};

/// The Windows host's table.
#[derive(Debug)]
pub struct Windows;

impl Host for Windows {
    const NAME: &'static str = "Windows";

    type Loop = WindowsLoop;
    type Window = WindowsWindow;
    type Displays = WindowsLoop;
    type Input = WindowsLoop;
    type Text = Tsf;
    type Accessibility = WindowsAccessibility;
    type Clipboard = WindowsClipboard;
    type PrimarySelection = Absent<position::PrimarySelection>;
    type Drag = WindowsLoop;
    type Haptics = WindowsHaptics;
    type Preferences = WindowsLoop;
    type Lifecycle = WindowsLoop;
    type Chrome = Absent<position::Chrome>;
    type Storage = UserDataDirs;
}

impl WindowsHost for Windows {
    fn launch_arguments() -> Vec<std::ffi::OsString> {
        crate::owner::launch_arguments::process_arguments()
    }

    /// The accessibility bridges, which answer UI Automation's question for
    /// the tree and hear of the keyboard the window gains or loses before the
    /// input ends what is held in it, which runs the application's code;
    /// the text services, which hear a window's moves the same way and answer
    /// nothing themselves; the window's own messages; the thread's one
    /// subscription to cloak changes, which answers nothing; its input (the
    /// mouse, pointers, wheel, keyboard and keyboard layout, and the precision
    /// touchpad's hit test and pacing timer); the session, whose lock and
    /// unlock it answers; and the drop target, which answers nothing. The
    /// hooks list disjoint messages
    /// (`the_window_hooks_answer_disjoint_messages`); what none answers gets
    /// the default procedure. A created window has its bridge already; it
    /// activates TSF, is watched for cloaks, then gets its input with its
    /// touchpad viewport, then hears its session, then registers its drop
    /// target. The accessibility bridges are the class's accessibility, which
    /// a window opens its own from; the text services are the class's text,
    /// which the window hands out; the window's own hook is the class's
    /// chrome, which the input asks whose caption buttons a window's are.
    fn window_class() -> WindowClass {
        let input = InputWindows::new();
        let text = Tsf::new();
        let accessibility = Rc::new(UiaWindows::default());
        let window = Rc::new(WindowProc);
        let hooks: WindowHooks = Rc::new([
            Rc::clone(&accessibility) as Rc<dyn WindowMessages>,
            Rc::clone(&text) as Rc<dyn WindowMessages>,
            Rc::clone(&window) as Rc<dyn WindowMessages>,
            Rc::new(CloakWatch::default()),
            Rc::new(OcclusionWatch::default()),
            Rc::clone(&input) as Rc<dyn WindowMessages>,
            Rc::new(SessionWindows::default()),
            DropTargetRegistration::new(),
        ]);
        WindowClass {
            hooks,
            input,
            text,
            chrome: window,
            accessibility,
            haptics: HapticWorker::new(),
            modal_loops: Rc::default(),
            held_paints: Rc::default(),
        }
    }

    fn preferences(owner: &OwnerSeeds<'_>) -> Result<Rc<dyn OwnerPreferences>, PlatformError> {
        Ok(Rc::new(preference_source_with(
            owner.signal,
            owner.dpi.clone(),
        )?))
    }

    fn notices(app: &Rc<AppDelivery>) -> Rc<dyn NoticeChannel> {
        Rc::new(SystemNotices::new(Rc::clone(app)))
    }

    fn lifecycle(owner: &OwnerSeeds<'_>) -> Rc<dyn OwnerLifecycle> {
        Rc::new(HostEvents::new(
            Rc::clone(owner.app),
            Rc::clone(owner.notices),
            owner.queue(),
        ))
    }

    /// The displays (display and work-area changes) and the preferences
    /// (setting changes) only observe, so their order carries no meaning; the
    /// lifecycle (session, power, lock and memory) answers the session-end
    /// query and the power broadcast, which nothing else hears.
    fn broadcast_subscribers(owner: &OwnerObjects<'_>) -> Vec<Rc<dyn Subscriber>> {
        vec![
            Rc::new(DisplayBroadcasts::new(owner.displays, owner.signal)),
            owner.preferences.broadcasts(),
            Rc::clone(owner.lifecycle) as Rc<dyn Subscriber>,
        ]
    }

    fn displays() -> Arc<dyn HostDisplays> {
        Arc::new(WindowsDisplays::new())
    }

    /// OLE drag and drop, whose sessions run from the owner window.
    fn drag() -> Rc<dyn HostDrag> {
        OleTransfer::new()
    }
}

/// The native Windows platform: Win32 windows and message loop, OLE drag and
/// drop, TSF text input and the system's clipboard, displays and preferences.
pub type WindowsPlatform = HostPlatform<Windows>;
// Owner-local (ADR-0327 §5): the platform and its window set never leave the
// thread that built them; another thread reaches it through its proxy.
static_assertions::assert_not_impl_any!(WindowsPlatform: Send, Sync);

impl HostPlatform<Windows> {
    /// Create a new Windows platform instance.
    ///
    /// # Errors
    /// [`PlatformError::UnsupportedOs`] on a build below FLUI's floor, which
    /// a Windows manifest does not keep from launching (ADR-0244 §3);
    /// [`PlatformError::Init`] when the owner thread's COM apartment, window
    /// class or owner window cannot be set up.
    pub fn try_new() -> Result<Self, PlatformError> {
        Self::try_new_with(None, None)
    }

    /// [`try_new`](Self::try_new) as the application's one instance in the
    /// session, with its unpackaged top-level windows carrying `app_id`, as
    /// `CurrentHost::start_single` and `CurrentHost::start_with` start it.
    pub(crate) fn try_new_with(
        instance: Option<FirstInstance>,
        app_id: Option<&flui_foundation::AppId>,
    ) -> Result<Self, PlatformError> {
        let build = WindowsBuild::read();
        crate::version::gate::refuse_below_floor(build)?;
        Self::at_build_for(build, instance, app_id)
    }

    /// The platform as it runs on `build`, which its windows' version gates
    /// read: a test with the build it names.
    #[cfg(test)]
    pub(crate) fn at_build(
        build: WindowsBuild,
        instance: Option<FirstInstance>,
    ) -> Result<Self, PlatformError> {
        Self::at_build_for(build, instance, None)
    }

    /// [`at_build`](Self::at_build) carrying `app_id` onto each unpackaged top-level window.
    pub(crate) fn at_build_for(
        build: WindowsBuild,
        instance: Option<FirstInstance>,
        app_id: Option<&flui_foundation::AppId>,
    ) -> Result<Self, PlatformError> {
        let app_id = app_id.cloned();
        Self::try_from_parts(
            move |positions| WindowSet::new_for(positions, build, app_id),
            |windows| WindowsLoop::try_new::<Windows>(Rc::clone(windows) as _, instance),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{DM_POINTERHITTEST, WM_SYSCOMMAND, WM_TIMER};

    use super::Windows;
    use crate::owner::windows::{WindowMessages, WindowsHost};

    /// How many of `hooks` answer `msg` with `wparam`.
    fn answering(hooks: &[Rc<dyn WindowMessages>], msg: u32, wparam: usize) -> usize {
        hooks
            .iter()
            .filter(|hook| hook.answers(msg, WPARAM(wparam)))
            .count()
    }

    /// The table's window hooks list disjoint messages, so the order the
    /// class's procedure offers them a message in decides nothing: no message
    /// number, and no timer or system command of the messages that carry one,
    /// is answered by two hooks. A `WM_TIMER` arm in the window's procedure
    /// that does not ask which timer fired would take the touchpad's.
    #[test]
    fn the_window_hooks_answer_disjoint_messages() {
        let hooks = <Windows as WindowsHost>::window_class().hooks;
        let answering = |msg, wparam| answering(&hooks, msg, wparam);
        for msg in 0..=0xFFFF_u32 {
            assert!(
                answering(msg, 0) <= 1,
                "message {msg:#06x} is answered by more than one hook"
            );
        }
        for wparam in 0..=0xFFFF_usize {
            assert!(
                answering(WM_TIMER, wparam) <= 1,
                "timer {wparam:#06x} is answered by more than one hook"
            );
            assert!(
                answering(WM_SYSCOMMAND, wparam) <= 1,
                "system command {wparam:#06x} is answered by more than one hook"
            );
        }
        // What the touchpad answers still reaches the input: the hit test,
        // and four timers in all, the window's modal deadline, the covered
        // window's timed frame, the covering an interaction holds back and the
        // touchpad's pump.
        assert_eq!(answering(DM_POINTERHITTEST, 0), 1);
        let timers = (0..=0xFFFF_usize)
            .filter(|&timer| answering(WM_TIMER, timer) == 1)
            .count();
        assert_eq!(
            timers, 4,
            "the modal deadline timer, the occluded timed frame, the deferred covering and the touchpad's"
        );
    }
}
