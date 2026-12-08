//! A member the generated Android SDK bindings do not declare does not compile (ADR-0377 §5).

mod android_sdk {
    pub mod android {
        pub mod os {
            include!("../../src/android_sdk/android/os.rs");
        }
    }
}

use android_sdk::android::os::VibratorApi26;

fn amplitude_control(env: &mut jni::Env<'_>, vibrator: &VibratorApi26<'_>) -> bool {
    vibrator.has_amplitude_controls(env).unwrap_or(false)
}

fn main() {
    let _ = amplitude_control;
}
