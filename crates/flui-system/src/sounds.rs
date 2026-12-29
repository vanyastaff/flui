//! The system's sounds, as the providers of the contract crate's
//! [`SoundCapability`](flui_platform::sound::SoundCapability).
//!
//! Each system plays its own. The alert of Windows and macOS is the one the
//! user chose there. Android's click follows the user's "touch sounds"
//! setting (`android::java::sounds`). iOS plays the click of its keyboard and
//! the tick of its picker, which the silent switch mutes. Linux rings the bell of
//! its window server, through the host (`ProviderContext::bell`). A call starts the
//! sound and returns, so it runs on the owner thread.

#[cfg(target_os = "linux")]
use flui_platform::UnsupportedReason;
use flui_platform::sound::SystemSound;
use flui_platform::{
    Unsupported,
    capability::ProviderContext,
    sound::{SoundBackend, SystemSounds},
};

/// The provider's answer on a Linux desktop, which rings through its window
/// server, whose connection is the host's.
#[cfg(target_os = "linux")]
pub(crate) fn provide(ctx: &ProviderContext<'_>) -> Result<SystemSounds, Unsupported> {
    let Some(bell) = ctx.bell() else {
        // A Wayland compositor without `xdg_system_bell_v1`.
        return Err(Unsupported::new(UnsupportedReason::NotOnThisDevice));
    };
    Ok(SystemSounds::new(DesktopBell(bell)))
}

/// The desktop's bell, its one sound: an alert.
#[cfg(target_os = "linux")]
struct DesktopBell(flui_platform::capability::Bell);

#[cfg(target_os = "linux")]
impl SoundBackend for DesktopBell {
    fn has(&self, sound: SystemSound) -> bool {
        sound == SystemSound::Alert
    }

    fn play(&self, _: SystemSound) {
        self.0.ring();
    }
}

/// The provider's answer.
#[cfg(not(target_os = "linux"))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "the signature of a capability's provider"
)]
pub(crate) fn provide(_: &ProviderContext<'_>) -> Result<SystemSounds, Unsupported> {
    Ok(SystemSounds::new(SystemPlayer))
}

/// [`SoundBackend`] over the system's own call.
#[cfg(not(target_os = "linux"))]
struct SystemPlayer;

/// A desktop's one sound of its own is its alert.
#[cfg(any(windows, target_os = "macos"))]
impl SoundBackend for SystemPlayer {
    fn has(&self, sound: SystemSound) -> bool {
        sound == SystemSound::Alert
    }

    fn play(&self, _: SystemSound) {
        #[cfg(target_os = "macos")]
        objc2_app_kit::NSBeep();
        #[cfg(windows)]
        beep();
    }
}

/// Play the sound the user chose as Windows' default beep.
#[cfg(windows)]
#[expect(unsafe_code, reason = "the beep is a Win32 call")]
fn beep() {
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::UI::WindowsAndMessaging::MB_OK;

    // SAFETY: the call takes a value and no pointer, on any thread.
    if let Err(error) = unsafe { MessageBeep(MB_OK) } {
        tracing::debug!(target: "flui_system::win32", %error, "the system did not beep");
    }
}

/// iOS's own recording for `sound`, by its number: the two Flutter 3.50.4
/// plays (`FlutterPlatformPlugin.mm`, lines 27 and 28).
#[cfg(target_os = "ios")]
fn recording(sound: SystemSound) -> Option<u32> {
    match sound {
        // The keyboard's click.
        SystemSound::Click => Some(1306),
        // A notch of a picker's wheel.
        SystemSound::Tick => Some(1157),
        // An alert of an iOS application is a notification's.
        _ => None,
    }
}

#[cfg(target_os = "ios")]
impl SoundBackend for SystemPlayer {
    fn has(&self, sound: SystemSound) -> bool {
        recording(sound).is_some()
    }

    #[expect(unsafe_code, reason = "Audio Services is a C interface")]
    fn play(&self, sound: SystemSound) {
        #[link(name = "AudioToolbox", kind = "framework")]
        unsafe extern "C" {
            /// `AudioServicesPlaySystemSound`: plays a short sound by its
            /// number and returns before it ends.
            // SAFETY: it takes an integer and keeps no pointer, and a number no
            // sound has plays nothing.
            safe fn AudioServicesPlaySystemSound(sound: u32);
        }
        if let Some(recording) = recording(sound) {
            AudioServicesPlaySystemSound(recording);
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use flui_platform::UnsupportedReason;
    use flui_platform::capability::Bell;
    use flui_platform::sound::SystemSound;

    use super::provide;
    use crate::testing::owner::TestOwner;

    /// An alert rings the host's bell and no other sound does; a desktop
    /// without a bell has no sounds.
    #[test]
    fn a_linux_alert_is_the_hosts_bell() {
        let owner = TestOwner::new();
        let refused = provide(&owner.ctx(None)).expect_err("no host installed a bell");
        assert_eq!(refused.reason, UnsupportedReason::NotOnThisDevice);

        let rung = Rc::new(Cell::new(0));
        let ring = Rc::clone(&rung);
        owner.offer_bell(Bell::new(move || ring.set(ring.get() + 1)));
        let sounds = provide(&owner.ctx(None)).expect("the host has a bell");
        for (sound, rings) in [
            (SystemSound::Click, 0),
            (SystemSound::Tick, 0),
            (SystemSound::Alert, 1),
        ] {
            rung.set(0);
            sounds.play(sound);
            assert_eq!(
                (sounds.has(sound), rung.get()),
                (rings > 0, rings),
                "{sound:?}"
            );
        }
    }
}
