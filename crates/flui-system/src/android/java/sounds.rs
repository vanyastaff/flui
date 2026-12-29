//! The click of a control, through `AudioManager.playSoundEffect`, which
//! plays it only where the user has "touch sounds" on.

use std::cell::OnceCell;

use flui_platform::Unsupported;
use flui_platform::UnsupportedReason;
use flui_platform::capability::ProviderContext;
use flui_platform::sound::{SoundBackend, SoundCapability, SystemSound, SystemSounds};

use super::app::AppContext;
use super::{Reach, host};
use crate::android_sdk::android::media::AudioManager;

/// The sounds of a UI runtime, made at its first acquisition: every control on
/// the screen asks for them, and each `AppContext` is a global reference, of
/// which a process has a bounded number.
#[derive(Default)]
struct RuntimeSounds(OnceCell<SystemSounds>);

/// The provider's answer.
pub(super) fn provide(ctx: &ProviderContext<'_>) -> Result<SystemSounds, Unsupported> {
    let made = ctx.runtime_local::<RuntimeSounds>();
    if let Some(sounds) = made.0.get() {
        return Ok(sounds.clone());
    }
    let (activity, java) = host::<SoundCapability>(ctx, Reach::FrameworkOnly)?;
    let context = AppContext::of(java, &activity)
        .ok_or_else(|| Unsupported::of::<SoundCapability>(UnsupportedReason::Unavailable))?;
    Ok(made
        .0
        .get_or_init(|| SystemSounds::new(AndroidSounds(context)))
        .clone())
}

struct AndroidSounds(AppContext);

impl SoundBackend for AndroidSounds {
    /// Android has no tick, and keeps its alerts for notifications.
    fn has(&self, sound: SystemSound) -> bool {
        sound == SystemSound::Click
    }

    fn play(&self, _: SystemSound) {
        // A failure is logged there, and a sound not heard is no failure of
        // the press it goes with.
        let _ = self.0.run("playing the click", |env, context| {
            let service = env.new_string("audio")?;
            let manager = context.get_system_service(env, &service)?;
            let manager = env.cast_local::<AudioManager<'_>>(manager)?;
            let click = AudioManager::FX_KEY_CLICK(env)?;
            manager.play_sound_effect(env, click)
        });
    }
}
