//! Whether the machine saves energy, as Windows tells the owner's broadcast receiver.
//!
//! Told, never asked: `SYSTEM_POWER_STATUS` and `PowerManager.EnergySaverStatus` say "off" for the
//! energy saver that Windows 11 24H2 runs above the battery's low mark, or on a machine without a
//! battery. Windows sends a power setting's value to a window as it registers for it, and again as
//! it changes.

use std::cell::{Cell, RefCell};

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
};
use windows::Win32::System::SystemServices::GUID_POWER_SAVING_STATUS;
use windows::Win32::UI::WindowsAndMessaging::{
    DEVICE_NOTIFY_WINDOW_HANDLE, PBT_POWERSETTINGCHANGE, WM_POWERBROADCAST,
};
use windows::core::{GUID, Owned};

/// `GUID_ENERGY_SAVER_STATUS` of `winnt.h`: 0 is off, 1 the standard mode and 2 the one of a low
/// battery. Windows 11 24H2 has it; the bindings do not. Its value is the example UUID of many a
/// text, and the one that Microsoft's "Power Setting GUIDs" gives.
pub(super) const ENERGY_SAVER_STATUS: GUID =
    GUID::from_u128(0x550e_8400_e29b_41d4_a716_4466_5544_0000);

/// A power setting that says the machine saves energy, as Windows last told it.
struct Setting {
    guid: GUID,
    saves: Cell<Option<bool>>,
}

impl Setting {
    const fn of(guid: GUID) -> Self {
        Self {
            guid,
            saves: Cell::new(None),
        }
    }
}

/// What Windows told of the machine's energy saver.
pub(super) struct EnergySaver {
    /// The energy saver of Windows 11 24H2, and the battery saver before it, which 24H2 still
    /// tells at a low battery.
    settings: [Setting; 2],
}

impl Default for EnergySaver {
    fn default() -> Self {
        Self {
            settings: [
                Setting::of(ENERGY_SAVER_STATUS),
                Setting::of(GUID_POWER_SAVING_STATUS),
            ],
        }
    }
}

impl EnergySaver {
    /// Whether either setting says that the machine saves energy; `None` before Windows told one.
    pub(super) fn saves(&self) -> Option<bool> {
        let told = self
            .settings
            .iter()
            .filter_map(|setting| setting.saves.get());
        told.reduce(|one, other| one || other)
    }

    /// Hear a message of the receiver's window; whether it told a new value.
    pub(super) fn hears(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        if message != WM_POWERBROADCAST || wparam.0 != PBT_POWERSETTINGCHANGE as usize {
            return false;
        }
        let setting =
            std::ptr::with_exposed_provenance::<POWERBROADCAST_SETTING>(lparam.0.cast_unsigned());
        if setting.is_null() || !setting.is_aligned() {
            return false;
        }
        // SAFETY: Windows sends this event with a pointer to the setting it is of, valid for the
        // message's dispatch.
        let POWERBROADCAST_SETTING {
            PowerSetting: guid,
            DataLength: length,
            ..
        } = unsafe { setting.read() };
        let Some(told) = self.settings.iter().find(|told| told.guid == guid) else {
            return false;
        };
        if usize::try_from(length).is_ok_and(|length| length < size_of::<u32>()) {
            return false;
        }
        // SAFETY: as above; the setting's `DataLength` bytes, a `DWORD` at the least, follow its
        // header, at whatever alignment the header leaves.
        let mode = unsafe { (&raw const (*setting).Data).cast::<u32>().read_unaligned() };
        let saves = Some(mode != 0);
        told.saves.replace(saves) != saves
    }
}

/// The registrations of a receiver's window for the settings [`EnergySaver`] reads, withdrawn as
/// they drop.
#[derive(Default)]
pub(super) struct Registrations(RefCell<Vec<Owned<HPOWERNOTIFY>>>);

impl Registrations {
    /// Have Windows tell `receiver` the settings of `energy`, now and as they change. One that this
    /// Windows does not know stays untold.
    pub(super) fn register(&self, receiver: HWND, energy: &EnergySaver) {
        let registered = energy.settings.iter().filter_map(|setting| {
            // SAFETY: the receiver is a live window of this thread, and Windows copies the GUID.
            let registration = unsafe {
                RegisterPowerSettingNotification(
                    HANDLE(receiver.0),
                    &raw const setting.guid,
                    DEVICE_NOTIFY_WINDOW_HANDLE,
                )
            };
            let registration = registration
                .inspect_err(|error| tracing::debug!(%error, "a power setting stays untold"))
                .ok()?;
            // SAFETY: the registration was just made and nothing else withdraws it.
            Some(unsafe { Owned::new(registration) })
        });
        self.0.replace(registered.collect());
    }

    /// Withdraw them, while the window they are of lives.
    pub(super) fn withdraw(&self) {
        drop(self.0.take());
    }
}
