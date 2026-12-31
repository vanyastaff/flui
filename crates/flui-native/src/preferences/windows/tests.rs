//! What only a run on Windows shows: the observers, the retired receiver and
//! the native units. The source's model is tested on every host
//! (`preferences::read`); public native tests remain in tests/.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::owner::signal::OwnerTurnSlot;
use crate::owner::sources::SystemPreferenceSource as _;
use crate::owner::windows::broadcast::Receiver;

/// Answers a test puts in front of the system's, and how often the source
/// asked.
#[derive(Default)]
pub(crate) struct Injection {
    answers: RefCell<VecDeque<Injected>>,
    asked: Cell<usize>,
}

/// One answer in place of the getters'.
#[expect(
    clippy::large_enum_variant,
    reason = "a test queues a few, each read once"
)]
pub(crate) enum Injected {
    Values(SystemPreferences),
    Fails,
    Panics,
}

impl Injection {
    /// What the read now asked answers; `None` lets the system answer.
    pub(super) fn next(&self) -> Option<Result<Sample, PlatformError>> {
        self.asked.set(self.asked.get() + 1);
        let answer = self.answers.borrow_mut().pop_front()?;
        Some(match answer {
            Injected::Values(values) => Ok(values.into()),
            Injected::Fails => Err(PlatformError::Preferences {
                message: "injected getter failure".into(),
            }),
            Injected::Panics => panic!("injected native getter panic"),
        })
    }
}

impl WindowsReads {
    /// The next reads answer `answers`, then the system again.
    pub(crate) fn inject(&self, answers: impl IntoIterator<Item = Injected>) {
        self.injected.answers.borrow_mut().extend(answers);
    }

    /// How often the source asked for its values.
    pub(crate) fn asked(&self) -> usize {
        self.injected.asked.get()
    }
}

/// Every `UISettings` change event this Windows offers is observed, the
/// accent's and the scroll bars' included: a setting whose only notice is
/// its own event is not missed. Red-check: drop an event from the list.
/// ```diff windows
/// src/preferences/windows.rs
/// -        for event in UiSettingsEvent::ALL {
/// +        for event in UiSettingsEvent::ALL.into_iter().skip(1) {
/// ```
#[test]
fn every_settings_event_is_observed() {
    let owner = CountedOwner::new();
    let source = preference_source(&owner.signal).expect("a native preference source");
    let observed: Vec<UiSettingsEvent> = source
        .system()
        .observers
        .iter()
        .map(|(event, _)| *event)
        .collect();
    assert_eq!(
        observed,
        [
            UiSettingsEvent::TextScale,
            UiSettingsEvent::Animations,
            UiSettingsEvent::Colors,
            UiSettingsEvent::AutoHideScrollBars,
        ]
    );
}

/// An owner whose posted turns are counted and run on request, with an
/// application callback that does nothing.
struct CountedOwner {
    signal: Arc<OwnerSignal>,
    slot: OwnerTurnSlot,
    posted: Arc<AtomicUsize>,
}

impl CountedOwner {
    fn new() -> Self {
        let posted = Arc::new(AtomicUsize::new(0));
        let signal = OwnerSignal::new({
            let posted = Arc::clone(&posted);
            Arc::new(move || {
                posted.fetch_add(1, Ordering::SeqCst);
                Ok(())
            })
        });
        signal.start().expect("the owner signal starts");
        let slot = OwnerTurnSlot::default();
        signal.register_in(&slot, Box::new(|| {}));
        Self {
            signal,
            slot,
            posted,
        }
    }

    /// Run every turn posted, and tell how many there were.
    fn run_posted(&self) -> usize {
        let mut turns = 0;
        while self
            .posted
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
                left.checked_sub(1)
            })
            .is_ok()
        {
            turns += 1;
            assert!(!self.signal.drive_in(&self.slot), "the owner quit");
        }
        turns
    }
}

/// A window the OS still owns after a failed `DestroyWindow` keeps its
/// context and its class, so a message it still gets runs against a source
/// that is gone, which wakes nobody, instead of a freed one; a successor's
/// receiver still wakes.
#[test]
fn a_receiver_the_os_keeps_stays_registered_and_inert() {
    use windows::Win32::UI::WindowsAndMessaging::{DestroyWindow, IsWindow, UnregisterClassW};
    use windows::core::PCWSTR;

    let owner = CountedOwner::new();
    let source = preference_source(&owner.signal).expect("a native preference source");
    let subscriber = source.broadcasts();
    let context = Rc::downgrade(&subscriber);
    let receiver = Receiver::try_new([subscriber], Rc::default()).expect("receiver");
    let hwnd = receiver.hwnd_for_test();
    let (class, instance) = receiver.class_for_test();
    owner.run_posted();
    crate::owner::windows::broadcast::send_for_test(hwnd, WM_SETTINGCHANGE, 0, 0);
    assert_eq!(owner.run_posted(), 1, "a live source hears its receiver");

    // The loop drops the source before its receiver retires.
    drop(source);
    let mut unregistered = false;
    receiver.retire_for_test(
        |_| Err(windows::Win32::Foundation::E_ACCESSDENIED.into()),
        |_, _| {
            unregistered = true;
            Ok(())
        },
    );
    assert!(
        context.upgrade().is_some(),
        "the kept window's context is still alive"
    );
    assert!(!unregistered, "the kept window's class is not retired");
    assert!(
        // SAFETY: `hwnd` is a handle this test created; `IsWindow` only asks.
        unsafe { IsWindow(Some(hwnd)) }.as_bool(),
        "the OS kept the window"
    );
    crate::owner::windows::broadcast::send_for_test(hwnd, WM_SETTINGCHANGE, 0, 0);
    assert_eq!(owner.run_posted(), 0, "a source that is gone wakes nobody");

    let successor = preference_source(&owner.signal).expect("a successor");
    let receiver = Receiver::try_new([successor.broadcasts()], Rc::default()).expect("receiver");
    owner.run_posted();
    receiver.send_with_for_test(WM_SETTINGCHANGE, 0, 0);
    assert_eq!(owner.run_posted(), 1, "the successor still wakes");

    // Retire what the failed destruction kept. Its context stays leaked.
    // SAFETY: this thread created the window, so it can destroy it.
    unsafe { DestroyWindow(hwnd) }.expect("the kept window is destroyed");
    // SAFETY: no window of the class is left.
    unsafe { UnregisterClassW(PCWSTR(class.as_ptr()), Some(instance)) }
        .expect("the kept class is retired");
}

/// The energy saver as the system tells the receiver: each of its two settings, on where either
/// is. Red-check: read the battery saver alone, and the standard mode of Windows 11 24H2 is
/// missed.
/// ```diff windows
/// src/preferences/windows/energy.rs
/// -            .filter_map(|setting| setting.saves.get());
/// +            .filter(|setting| setting.guid == GUID_POWER_SAVING_STATUS)
/// +            .filter_map(|setting| setting.saves.get());
/// ```
#[test]
fn the_energy_saver_is_what_the_receiver_heard() {
    use windows::Win32::System::SystemServices::{
        GUID_CONSOLE_DISPLAY_STATE, GUID_POWER_SAVING_STATUS,
    };
    use windows::Win32::UI::WindowsAndMessaging::{PBT_POWERSETTINGCHANGE, WM_POWERBROADCAST};
    use windows::core::GUID;

    /// A `POWERBROADCAST_SETTING` with the whole of its `DWORD`.
    #[repr(C)]
    struct Told {
        setting: GUID,
        length: u32,
        mode: u32,
    }

    let owner = CountedOwner::new();
    let source = preference_source(&owner.signal).expect("a native preference source");
    let receiver = Receiver::try_new([source.broadcasts()], Rc::default()).expect("a receiver");
    owner.run_posted();
    let tells = |setting, mode, length| {
        let told = Told {
            setting,
            length,
            mode,
        };
        let told = (&raw const told).expose_provenance().cast_signed();
        receiver.send_with_for_test(WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE as usize, told);
        (owner.run_posted(), source.system().energy.saves())
    };
    // From what this machine is in to a known state.
    for setting in [energy::ENERGY_SAVER_STATUS, GUID_POWER_SAVING_STATUS] {
        tells(setting, 0, 4);
    }
    assert_eq!(tells(energy::ENERGY_SAVER_STATUS, 0, 4), (0, Some(false)));
    assert_eq!(tells(energy::ENERGY_SAVER_STATUS, 1, 4), (1, Some(true)));
    let read = source.sample().expect("a read");
    assert_eq!(read.energy_saver(), Some(true), "the snapshot carries it");
    // A read outside a turn owes the application one for what it found.
    source.delivered(&read);
    owner.run_posted();
    assert_eq!(tells(energy::ENERGY_SAVER_STATUS, 2, 4), (0, Some(true)));
    assert_eq!(tells(GUID_POWER_SAVING_STATUS, 1, 4), (1, Some(true)));
    assert_eq!(tells(energy::ENERGY_SAVER_STATUS, 0, 4), (1, Some(true)));
    assert_eq!(tells(GUID_CONSOLE_DISPLAY_STATE, 0, 4), (0, Some(true)));
    assert_eq!(tells(GUID_POWER_SAVING_STATUS, 0, 2), (0, Some(true)));
    assert_eq!(tells(GUID_POWER_SAVING_STATUS, 0, 4), (1, Some(false)));
    receiver.send_with_for_test(WM_POWERBROADCAST, PBT_POWERSETTINGCHANGE as usize, 0);
    assert_eq!(owner.run_posted(), 0, "a setting that is not there");
}

fn vertical_wheel_count_is_lines_until_the_page_sentinel() {
    // WHEEL_PAGESCROLL is UINT_MAX; zero disables the axis and stays a count.
    for (count, expected) in [
        (0, WheelStep::Lines(0)),
        (1, WheelStep::Lines(1)),
        (3, WheelStep::Lines(3)),
        (u32::MAX - 1, WheelStep::Lines(u32::MAX - 1)),
        (u32::MAX, WheelStep::Page),
    ] {
        assert_eq!(
            vertical_wheel(count),
            expected,
            "vertical wheel count {count}"
        );
    }
}

fn horizontal_wheel_characters_are_never_a_page() {
    // SPI_GETWHEELSCROLLCHARS has no page sentinel: UINT_MAX is a character count.
    for (lines, characters) in [(3, 3), (0, 0), (u32::MAX, u32::MAX), (3, u32::MAX)] {
        let wheel = wheel_preferences(lines, characters);
        assert_eq!(
            wheel.horizontal_characters(),
            Some(characters),
            "lines {lines}, characters {characters}"
        );
        assert_eq!(
            wheel.vertical(),
            Some(vertical_wheel(lines)),
            "lines {lines}, characters {characters}"
        );
    }
}

fn drag_metric_is_a_half_extent_of_the_same_magnitude() {
    let invalid = Err(PreferenceQueryError::Invalid(
        flui_platform::InvalidPreference::GestureArea,
    ));
    for (metric, expected) in [
        (0, Ok(0)),
        (4, Ok(4)),
        (-4, Ok(4)),
        (i32::MAX, Ok(i32::MAX)),
        (-i32::MAX, Ok(i32::MAX)),
        // |i32::MIN| exists only after widening, and does not fit back.
        (i32::MIN, invalid),
    ] {
        assert_eq!(drag_extent(metric), expected, "drag metric {metric}");
    }
}

#[test]
fn native_unit_conversions() {
    crate::table_test::run_table(
        "native_unit_conversions",
        &[
            (
                "vertical_wheel_count_is_lines_until_the_page_sentinel",
                vertical_wheel_count_is_lines_until_the_page_sentinel as fn(),
            ),
            (
                "horizontal_wheel_characters_are_never_a_page",
                horizontal_wheel_characters_are_never_a_page as fn(),
            ),
            (
                "drag_metric_is_a_half_extent_of_the_same_magnitude",
                drag_metric_is_a_half_extent_of_the_same_magnitude as fn(),
            ),
        ],
    );
}
