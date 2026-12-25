//! The headless host's input: the availability a test makes the backend
//! report, the simulated devices it attaches and removes, and the keyboard
//! layout the loop keeps. A test injects pointer and key input already
//! assembled, through a window's callbacks (`HeadlessHostWindow`).

use std::num::NonZeroU64;
use std::rc::Rc;

use flui_foundation::IdMint;
use flui_platform::input::capabilities::PointerKindSet;
use flui_platform::input::pointer::{DeviceId, PointerDeviceChange, PointerKind};
use flui_platform::{EventTime, PlatformInput};

use crate::host;
use crate::input::assembly::{DeviceRegistry, NativeDevice};

use crate::owner::headless::{HeadlessLoop, HeadlessState, SimulatedDevices};
#[cfg(feature = "scripted")]
use crate::{host::Host, platform::HostPlatform};

/// The headless platform's input controls: builders and handles taken before
/// [`Platform::run`](crate::Platform::run) consumes it.
#[cfg(feature = "scripted")]
impl<H: Host<Loop = HeadlessLoop>> HostPlatform<H> {
    /// Report `availability` as what this backend implements (its device
    /// presence is ignored: attached devices come from
    /// [`input_devices`](Self::input_devices)). Without it the headless
    /// backend reports pen, precise scrolling, trackpad gestures and every kind of input
    /// region `Native`, since a test can synthesize or record all of them,
    /// and outgoing drags `Unavailable`. A window takes input regions while this
    /// says some kind is available, and drops the regions of the kinds it does not.
    #[must_use]
    pub fn with_input_availability(
        self,
        availability: flui_platform::input::capabilities::InputCapabilities,
    ) -> Self {
        self.owner()
            .with_state(|state| state.input_availability = availability);
        self
    }

    /// Run beside another instance of the application, whose name the desktop
    /// calls ([`OwnerPlatform::answers_the_desktop`](crate::OwnerPlatform::answers_the_desktop)).
    #[must_use]
    pub fn beside_another_instance(self) -> Self {
        self.owner()
            .with_state(|state| state.answers_the_desktop = false);
        self
    }

    /// A handle that attaches and removes simulated input devices, valid
    /// across [`Platform::run`](crate::Platform::run). Each change reaches every open window as a
    /// device event and a capability change, in order with its other input;
    /// a window opened later has the devices in its initial snapshot.
    #[must_use]
    pub fn input_devices(&self) -> HeadlessInputDevices {
        HeadlessInputDevices {
            state: std::rc::Rc::downgrade(&self.owner().state),
        }
    }
}

impl host::Input<HeadlessLoop> for HeadlessInputDevices {
    fn keyboard_layout(owner: &HeadlessLoop) -> String {
        owner.with_state(|state| state.keyboard_layout.clone())
    }

    fn on_keyboard_layout_change(owner: &HeadlessLoop, callback: Box<dyn FnMut()>) {
        let slot = owner.with_state(|state| Rc::clone(&state.layout_callback));
        slot.register(callback);
    }
}

/// Attaches and removes simulated input devices on a [`HeadlessPlatform`](crate::testing::HeadlessPlatform)
/// ([`HeadlessPlatform::input_devices`](crate::testing::HeadlessPlatform::input_devices)).
#[derive(Clone)]
pub struct HeadlessInputDevices {
    state: std::rc::Weak<std::cell::RefCell<HeadlessState>>,
}

impl std::fmt::Debug for HeadlessInputDevices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HeadlessInputDevices")
            .finish_non_exhaustive()
    }
}

impl HeadlessInputDevices {
    /// Attach a device of `kind`: every open window receives
    /// [`DeviceAdded`](flui_platform::input::pointer::PointerEvent::DeviceAdded),
    /// then the capability change. The id its events carry; `None` once the
    /// platform is gone or device ids are exhausted.
    pub fn attach(&self, kind: PointerKind) -> Option<DeviceId> {
        use flui_platform::input::pointer::PointerEvent;
        let state = self.state.upgrade()?;
        let (change, windows) = {
            let mut state = state.borrow_mut();
            let time = EventTime::from_nanos(crate::input::event_timestamp_ns());
            let change = state.devices.attach(kind, time)?;
            let windows = state.windows.deliveries_of_all();
            (change, windows)
        };
        for callbacks in windows {
            callbacks.dispatch_input(PlatformInput::Pointer(PointerEvent::DeviceAdded(change)));
        }
        Some(change.device)
    }

    /// Switch the simulated system's keyboard layout to `name`, as a user
    /// switching layouts does: when the name moved, the registered keyboard
    /// layout callback (`host::Input::on_keyboard_layout_change`) is called, with
    /// no lock of the platform held; its panic resumes here, the caller's
    /// frame, as a handler's does on the headless host. `false` once the
    /// platform is gone.
    pub fn set_keyboard_layout(&self, name: &str) -> bool {
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        let changed = {
            let mut state = state.borrow_mut();
            (state.keyboard_layout != name).then(|| {
                name.clone_into(&mut state.keyboard_layout);
                Rc::clone(&state.layout_callback)
            })
        };
        if let Some(callback) = changed {
            callback.changed().or_resume(());
        }
        true
    }

    /// Remove the device `id` named: every open window receives
    /// [`DeviceRemoved`](flui_platform::input::pointer::PointerEvent::DeviceRemoved),
    /// then the capability change. A simulated device has no contacts of its
    /// own to cancel: a test injects its pointer input already assembled.
    /// `false` when it was not attached.
    pub fn remove(&self, id: DeviceId) -> bool {
        use flui_platform::input::pointer::PointerEvent;
        let Some(state) = self.state.upgrade() else {
            return false;
        };
        let (removed, windows) = {
            let mut state = state.borrow_mut();
            let time = EventTime::from_nanos(crate::input::event_timestamp_ns());
            let Some(removed) = state.devices.remove(id, time) else {
                return false;
            };
            let windows = state.windows.deliveries_of_all();
            (removed, windows)
        };
        for callbacks in windows {
            callbacks.dispatch_input(PlatformInput::Pointer(PointerEvent::DeviceRemoved(removed)));
        }
        true
    }
}

/// The simulated system's pointer devices, as the headless loop holds them
/// ([`SimulatedDevices`]): presence and device ids from one registry, and the
/// native label each device is minted under, never one twice.
#[derive(Default)]
pub(crate) struct AttachedDevices {
    registry: DeviceRegistry,
    labels: IdMint<NonZeroU64>,
}

impl SimulatedDevices for AttachedDevices {
    fn attach(&mut self, kind: PointerKind, time: EventTime) -> Option<PointerDeviceChange> {
        let label = self.labels.next().ok()?;
        self.registry
            .add_device(NativeDevice(label.get()), kind, time)
    }

    fn remove(&mut self, id: DeviceId, time: EventTime) -> Option<PointerDeviceChange> {
        let native = self.registry.native(id)?;
        self.registry.remove_device(native, time)
    }

    fn present(&self) -> PointerKindSet {
        self.registry.present()
    }
}
