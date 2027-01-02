//! The Windows host's system preferences: WinRT's `UISettings` and
//! `AccessibilitySettings` and the Win32 system metrics and parameters,
//! sampled on the owner's STA independently of any window.
//!
//! The owner keeps the source (`OwnerPreferences`), the model the AppKit,
//! Android and Web hosts share (`preferences::read`): the WinRT events and the
//! owner's broadcast receiver tell it of changes, and the message loop reads
//! again at the retry a failed read owes. Whether the machine saves energy is
//! told by the receiver alone (`energy`).

// WinRT activation and initialization, and the Win32 metric queries. Each
// `unsafe` block states its invariant.
#![expect(
    unsafe_code,
    reason = "WinRT activation and initialization and the Win32 metric queries have no safe wrapper"
)]

use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{DevicePixelRatio, Size};
use flui_platform::{
    GesturePreferences, MotionPreference, NativeMouseGeometry, PreferenceQueryError,
    ScrollBarPreferences, ScrollBarVisibility, SrgbColor, SystemPreferences, TextSmoothing,
    WheelPreferences, WheelStep,
};
use windows::Foundation::TypedEventHandler;
use windows::UI::ViewManagement::{AccessibilitySettings, UIColorType, UISettings};
use windows::Win32::Foundation::{
    E_NOINTERFACE, GetLastError, HWND, LPARAM, LRESULT, SetLastError, WIN32_ERROR, WPARAM,
};
use windows::Win32::System::WinRT::{
    RO_INIT_SINGLETHREADED, RoActivateInstance, RoInitialize, RoUninitialize,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;
use windows::Win32::UI::WindowsAndMessaging::{
    FE_FONTSMOOTHINGCLEARTYPE, SM_CXDOUBLECLK, SM_CXDRAG, SM_CYDOUBLECLK, SM_CYDRAG,
    SPI_GETFONTSMOOTHING, SPI_GETFONTSMOOTHINGTYPE, SPI_GETWHEELSCROLLCHARS,
    SPI_GETWHEELSCROLLLINES, SYSTEM_METRICS_INDEX, SYSTEM_PARAMETERS_INFO_ACTION,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW, WM_DWMCOLORIZATIONCOLORCHANGED,
    WM_SETTINGCHANGE,
};
use windows::core::{Interface, RuntimeName};

use crate::PlatformError;
use crate::owner::panic_boundary::{AfterPanic, contain_owner_callback, os_entry};
use crate::owner::signal::OwnerSignal;
use crate::owner::windows::broadcast::Subscriber;
use crate::owner::windows::control::OwnerPreferences;
use crate::owner::windows::imports::Win32Dpi;
use crate::preferences::read::{NoticedPreferences, Notices, Retrying, Sample, SystemReads};

use energy::{EnergySaver, Registrations};

mod energy;
mod languages;
mod regional;
#[cfg(test)]
mod retry_tests;
#[cfg(test)]
mod tests;

/// The Windows host's preference source: the model of `read` over what
/// Windows supplies.
pub(crate) type PreferenceSource = NoticedPreferences<WindowsReads>;

/// Windows' side of the source: the `UISettings` events that say something
/// changed and the getters that read everything again. Native subscriptions
/// and interfaces belong to the owner context, not its `Send + Sync` platform
/// wrapper; they retire before the WinRT entry. The system's setting
/// broadcasts reach the source through the owner's broadcast receiver
/// (`OwnerPreferences::broadcasts`).
pub(crate) struct WindowsReads {
    ui: UISettings,
    accessibility: AccessibilitySettings,
    /// What the broadcast receiver heard of the machine's energy saver.
    energy: Rc<EnergySaver>,
    /// Each `UISettings` change event the source registered, with its token.
    observers: Vec<(UiSettingsEvent, i64)>,
    dpi: Win32Dpi,
    #[cfg(test)]
    injected: tests::Injection,
    _entry: WinRtEntry,
}

/// A source that wakes the owner behind `signal` when a preference changes.
#[cfg(test)]
pub(crate) fn preference_source(
    signal: &Arc<OwnerSignal>,
) -> Result<PreferenceSource, PlatformError> {
    preference_source_with(
        signal,
        Win32Dpi::for_build(crate::version::gate::windows::WindowsBuild::read()),
    )
}

/// [`preference_source`] using the platform's build-gated `dpi` table.
pub(crate) fn preference_source_with(
    signal: &Arc<OwnerSignal>,
    dpi: Win32Dpi,
) -> Result<PreferenceSource, PlatformError> {
    NoticedPreferences::try_observing(signal, move |notices| WindowsReads::observing(notices, dpi))
}

impl WindowsReads {
    /// Observe every change event this Windows has, telling `notices` of each.
    fn observing(notices: &Notices, dpi: Win32Dpi) -> Result<Self, PlatformError> {
        let entry = WinRtEntry::enter().map_err(native_error)?;
        // SAFETY: this owner holds its WinRT entry; class strings are owned.
        // Direct activation avoids the generated process-wide factory cache,
        // which can retain a factory beyond the previous host's apartment.
        let ui = unsafe { RoActivateInstance(&UISettings::NAME.into()) }
            .and_then(|instance| instance.cast())
            .map_err(native_error)?;
        // SAFETY: the same live owner entry guards this activation and its result.
        let accessibility = unsafe { RoActivateInstance(&AccessibilitySettings::NAME.into()) }
            .and_then(|instance| instance.cast())
            .map_err(native_error)?;
        let mut reads = Self {
            ui,
            accessibility,
            energy: Rc::default(),
            observers: Vec::with_capacity(UiSettingsEvent::ALL.len()),
            dpi,
            #[cfg(test)]
            injected: tests::Injection::default(),
            _entry: entry,
        };
        // Each registration is owned as soon as it succeeds: a later failure
        // drops the reads, which revoke the earlier ones.
        for event in UiSettingsEvent::ALL {
            if let Some(token) = event.observe(&reads.ui, notices)? {
                reads.observers.push((event, token));
            }
        }
        Ok(reads)
    }
}

impl SystemReads for WindowsReads {
    fn read(&self, previous: Option<&SystemPreferences>) -> Result<Sample, PlatformError> {
        #[cfg(test)]
        if let Some(answer) = self.injected.next() {
            return answer;
        }
        let told = sample(&self.ui, &self.accessibility, &self.dpi, previous);
        Ok(told.with_energy_saver(self.energy.saves()))
    }

    fn now(&self) -> web_time::Instant {
        web_time::Instant::now()
    }

    /// The message loop waits no longer than the retry, whatever the windows
    /// do, and reads then.
    fn retrying(&self) -> Retrying<'_> {
        Retrying::AtLoopDeadline
    }
}

/// What the owner asks of the source it keeps.
impl OwnerPreferences for PreferenceSource {
    fn retry_deadline(&self) -> Option<web_time::Instant> {
        NoticedPreferences::retry_deadline(self)
    }

    fn saves_energy(&self) -> bool {
        self.system().energy.saves() == Some(true)
    }

    /// Setting changes, which the owner's broadcast receiver tells this
    /// source of.
    fn broadcasts(&self) -> Rc<dyn Subscriber> {
        Rc::new(PreferenceBroadcasts {
            notices: self.notices(),
            energy: Rc::clone(&self.system().energy),
            registrations: Registrations::default(),
        })
    }

    fn mouse_gestures(&self, dpi: u32) -> Result<GesturePreferences, PreferenceQueryError> {
        mouse_gestures(&self.system().dpi, dpi)
    }
}

/// The preference source's part of the system's broadcasts: setting changes,
/// which make the source ask the system again and wake the owner. It only
/// observes, so every other subscriber hears the same message. It holds the
/// source as its other observers do, so a receiver that outlives it wakes
/// nobody.
struct PreferenceBroadcasts {
    notices: Notices,
    energy: Rc<EnergySaver>,
    registrations: Registrations,
}

impl Subscriber for PreferenceBroadcasts {
    fn attach(&self, receiver: HWND) {
        self.registrations.register(receiver, &self.energy);
    }

    fn detach(&self, _receiver: HWND) {
        self.registrations.withdraw();
    }

    fn message(
        &self,
        _hwnd: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        // A setting change, or a change of the colour DWM tints frames with,
        // which follows the accent; `UISettings.ColorValuesChanged` reports
        // the same change, and one owner turn reads both.
        let changed = message == WM_SETTINGCHANGE || message == WM_DWMCOLORIZATIONCOLORCHANGED;
        if changed || self.energy.hears(message, wparam, lparam) {
            self.notices.notice_and_wake();
        }
        None
    }
}

/// The double-click interval and the mouse geometry at `dpi`, read together:
/// what a window's clicks and gestures are measured with, and, at 96 DPI,
/// the snapshot's window-independent reading.
fn mouse_gestures(
    dpi_api: &Win32Dpi,
    dpi: u32,
) -> Result<GesturePreferences, PreferenceQueryError> {
    // SAFETY: this getter takes no pointers and only reads the system setting.
    let double_click = unsafe { GetDoubleClickTime() };
    Ok(GesturePreferences::default()
        .with_double_click_interval(Duration::from_millis(u64::from(double_click)))
        .with_native_mouse_geometry(mouse_geometry(dpi_api, dpi)?))
}

/// The source an owner keeps, as the type this file built: the tests reach
/// its failure injection through it.
#[cfg(test)]
pub(crate) fn kept(source: Rc<dyn OwnerPreferences>) -> Rc<PreferenceSource> {
    let source: Rc<dyn std::any::Any> = source;
    source
        .downcast()
        .expect("BUG: the Windows tables keep this file's source")
}

impl Drop for WindowsReads {
    fn drop(&mut self) {
        // A failed revocation can retain the delegate, which captures only the
        // source's notices: they do nothing once the source goes, and it goes
        // before this (`NoticedPreferences`).
        for (event, token) in self.observers.drain(..) {
            if let Err(error) = event.revoke(&self.ui, token) {
                contain_owner_callback(
                    || tracing::warn!(%error, ?event, "preference observer revocation failed"),
                );
            }
        }
    }
}

/// A `UISettings` change event the source observes: each only says that
/// something changed, and the owner's turn reads every value again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UiSettingsEvent {
    TextScale,
    Animations,
    /// The accent and the other UI colours.
    Colors,
    /// "Always show scrollbars" (Windows 10 1809).
    AutoHideScrollBars,
}

impl UiSettingsEvent {
    const ALL: [Self; 4] = [
        Self::TextScale,
        Self::Animations,
        Self::Colors,
        Self::AutoHideScrollBars,
    ];

    /// Register this event's delegate, which tells `notices`; its
    /// token, or `None` where this Windows has no such event.
    fn observe(self, ui: &UISettings, notices: &Notices) -> Result<Option<i64>, PlatformError> {
        let notices = notices.clone();
        let registered = match self {
            Self::TextScale => ui.TextScaleFactorChanged(&TypedEventHandler::new(move |_, _| {
                notify_from_os("the text-scale delegate", &notices)
            })),
            Self::Animations => {
                ui.AnimationsEnabledChanged(&TypedEventHandler::new(move |_, _| {
                    notify_from_os("the animations delegate", &notices)
                }))
            }
            Self::Colors => ui.ColorValuesChanged(&TypedEventHandler::new(move |_, _| {
                notify_from_os("the colour-values delegate", &notices)
            })),
            Self::AutoHideScrollBars => {
                ui.AutoHideScrollBarsChanged(&TypedEventHandler::new(move |_, _| {
                    notify_from_os("the scroll-bar delegate", &notices)
                }))
            }
        };
        unless_missing(registered)
    }

    fn revoke(self, ui: &UISettings, token: i64) -> windows::core::Result<()> {
        match self {
            Self::TextScale => ui.RemoveTextScaleFactorChanged(token),
            Self::Animations => ui.RemoveAnimationsEnabledChanged(token),
            Self::Colors => ui.RemoveColorValuesChanged(token),
            Self::AutoHideScrollBars => ui.RemoveAutoHideScrollBarsChanged(token),
        }
    }
}

/// One successful WinRT entry, independent of the platform's outer COM entry.
struct WinRtEntry(PhantomData<Rc<()>>);

impl WinRtEntry {
    fn enter() -> windows::core::Result<Self> {
        // SAFETY: the platform gate admitted its STA owner. Only a successful
        // call (including S_FALSE) creates the guard that balances this entry.
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        Ok(Self(PhantomData))
    }
}

impl Drop for WinRtEntry {
    fn drop(&mut self) {
        // SAFETY: this !Send guard balances exactly one entry on this thread;
        // WindowsReads declares it after the interfaces so they retire first.
        unsafe { RoUninitialize() };
    }
}

fn native_error(error: windows::core::Error) -> PlatformError {
    PlatformError::Preferences {
        message: error.to_string(),
    }
}

/// Whether the edges of text are smoothed, and by ClearType.
fn clear_type() -> Result<bool, PlatformError> {
    Ok(system_number(SPI_GETFONTSMOOTHING)? != 0
        && system_number(SPI_GETFONTSMOOTHINGTYPE)? == FE_FONTSMOOTHINGCLEARTYPE)
}

fn system_number(action: SYSTEM_PARAMETERS_INFO_ACTION) -> Result<u32, PlatformError> {
    let mut count = 0_u32;
    // SAFETY: every caller uses an SPI getter that writes exactly one UINT or
    // BOOL into the live output local. No update flags or input buffer are
    // supplied.
    unsafe {
        SystemParametersInfoW(
            action,
            0,
            Some((&raw mut count).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .map_err(native_error)?;
    Ok(count)
}

fn vertical_wheel(count: u32) -> WheelStep {
    // WinUser.h defines WHEEL_PAGESCROLL as UINT_MAX for vertical lines only;
    // SPI_GETWHEELSCROLLCHARS returns a character count. windows-rs 0.62.2
    // does not emit that macro as a binding.
    if count == u32::MAX {
        WheelStep::Page
    } else {
        WheelStep::Lines(count)
    }
}

/// The wheel preferences of one native read: vertical line count and horizontal
/// character count, kept as the separate units Windows reports them in.
fn wheel_preferences(lines: u32, characters: u32) -> WheelPreferences {
    WheelPreferences::default()
        .with_vertical(vertical_wheel(lines))
        .with_horizontal_characters(characters)
}

/// A `SM_CXDRAG`/`SM_CYDRAG` metric as a drag half-extent.
///
/// These already denote displacement on each side, unlike the full
/// double-click rectangle. Their documented negative form has the same
/// magnitude; widen before absolute value and refuse an unrepresentable size.
fn drag_extent(metric: i32) -> Result<i32, PreferenceQueryError> {
    i32::try_from(i64::from(metric).abs())
        .map_err(|_| flui_platform::InvalidPreference::GestureArea.into())
}

/// Query mouse metrics at the consuming coordinate context, without subscribing.
fn mouse_geometry(
    dpi_api: &Win32Dpi,
    dpi: u32,
) -> Result<NativeMouseGeometry, PreferenceQueryError> {
    let ratio = DevicePixelRatio::try_new(f64::from(dpi) / 96.0).ok_or(
        PreferenceQueryError::Unsupported(flui_platform::Unsupported::new(
            flui_platform::UnsupportedReason::Unavailable,
        )),
    )?;
    let metric = |index: SYSTEM_METRICS_INDEX| -> Result<i32, PreferenceQueryError> {
        // SAFETY: `SetLastError` and `GetLastError` touch only this thread's Win32
        // error slot so a legitimate zero metric cannot inherit an older API failure.
        let (value, error) = unsafe {
            SetLastError(WIN32_ERROR(0));
            let value = dpi_api.system_metrics(index, dpi);
            (value, GetLastError())
        };
        if value == 0 && error.0 != 0 {
            return Err(PreferenceQueryError::failed(
                windows::core::Error::from(error).to_string(),
            ));
        }
        Ok(value)
    };
    let double_click = Size::new(metric(SM_CXDOUBLECLK)?, metric(SM_CYDOUBLECLK)?);
    let drag = Size::new(
        drag_extent(metric(SM_CXDRAG)?)?,
        drag_extent(metric(SM_CYDRAG)?)?,
    );
    Ok(NativeMouseGeometry::try_new(double_click, drag, ratio)?)
}

/// One read of every value, each getter on its own: a getter that fails
/// leaves its value as `previous` has it (none on a cold source) and marks
/// the read incomplete, so it is retried while the others stand.
fn sample(
    ui: &UISettings,
    accessibility: &AccessibilitySettings,
    dpi_api: &Win32Dpi,
    previous: Option<&SystemPreferences>,
) -> Sample {
    let mut sample = Sample::over(previous);
    sample.take(
        "text scale",
        ui.TextScaleFactor().map_err(native_error),
        |values, scale| values.with_text_scale(scale).map_err(refused),
    );
    sample.take(
        "motion",
        ui.AnimationsEnabled().map_err(native_error),
        |values, enabled| {
            Ok(values.with_motion(if enabled {
                MotionPreference::NoPreference
            } else {
                MotionPreference::Reduce
            }))
        },
    );
    sample.take(
        "high contrast",
        accessibility.HighContrast().map_err(native_error),
        |values, high| Ok(values.with_high_contrast(high)),
    );
    sample.take("locales", languages::sample(), |values, locales| {
        Ok(values
            .with_regional(regional::sample(locales.first()))
            .with_locales(locales))
    });
    // This window-independent reading detects changes. Exact presentation
    // metrics are queried separately at its actual DPI.
    sample.take(
        "mouse gestures",
        mouse_gestures(dpi_api, 96).map_err(|error| PlatformError::Preferences {
            message: error.to_string(),
        }),
        |values, gestures| Ok(values.with_gestures(gestures)),
    );
    sample.take(
        "wheel",
        system_number(SPI_GETWHEELSCROLLLINES)
            .and_then(|lines| Ok((lines, system_number(SPI_GETWHEELSCROLLCHARS)?))),
        |values, (lines, characters)| Ok(values.with_wheel(wheel_preferences(lines, characters))),
    );
    sample.take("text smoothing", clear_type(), |values, clear_type| {
        Ok(values.with_text_smoothing(if clear_type {
            TextSmoothing::Subpixel { order: None }
        } else {
            TextSmoothing::Grayscale
        }))
    });
    sample.take(
        "accent colour",
        unless_missing(ui.GetColorValue(UIColorType::Accent)),
        |values, accent| Ok(values.with_accent_color(accent.map(accent_color))),
    );
    sample.take(
        "scroll bars",
        unless_missing(ui.AutoHideScrollBars()),
        |values, auto_hide| {
            Ok(values.with_scroll_bars(
                auto_hide.map_or_else(ScrollBarPreferences::default, scroll_bars),
            ))
        },
    );
    sample
}

fn refused(error: flui_platform::InvalidPreference) -> PlatformError {
    PlatformError::Preferences {
        message: error.to_string(),
    }
}

/// The OS's call of a `UISettings` delegate named `name`: one notice inside
/// the OS-entry boundary.
fn notify_from_os(name: &'static str, notices: &Notices) -> windows::core::Result<()> {
    os_entry(name, (), AfterPanic::Answer(|()| Ok(())), || {
        notices.notice_and_wake();
        Ok(())
    })
}

/// `UISettings`' accent, an 8-bit sRGB colour with its alpha.
fn accent_color(color: windows::UI::Color) -> SrgbColor {
    SrgbColor::from_rgba8(color.R, color.G, color.B, color.A)
}

/// "Always show scrollbars" off lets scroll bars collapse while the content
/// rests; on keeps them shown. Windows has no setting for a click in the
/// track, which pages (Shift-click jumps), so that stays unobserved.
fn scroll_bars(auto_hide: bool) -> ScrollBarPreferences {
    ScrollBarPreferences::default().with_visibility(if auto_hide {
        ScrollBarVisibility::WhenScrolling
    } else {
        ScrollBarVisibility::Always
    })
}

/// A getter's value, or `None` where this Windows lacks the interface that
/// carries it (an older `IUISettings` revision): no observation, not a
/// failed read.
fn unless_missing<T>(read: windows::core::Result<T>) -> Result<Option<T>, PlatformError> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == E_NOINTERFACE => Ok(None),
        Err(error) => Err(native_error(error)),
    }
}
