//! The handle of the system's sounds: a sound the system has is played, and one
//! it has not is never replaced by another.

use flui_platform::sound::{SystemSound, SystemSounds};
use flui_platform::testing::RecordedSounds;

const EVERY: [SystemSound; 3] = [SystemSound::Click, SystemSound::Tick, SystemSound::Alert];

#[test]
fn a_sound_the_system_has_is_played_and_another_is_not() {
    for only in [
        &[][..],
        &[SystemSound::Alert],
        &[SystemSound::Click, SystemSound::Tick],
        &EVERY,
    ] {
        let system = RecordedSounds::only(only);
        let sounds = SystemSounds::new(system.clone());
        for sound in EVERY {
            assert_eq!(sounds.has(sound), only.contains(&sound), "{sound:?}");
            sounds.play(sound);
        }
        assert_eq!(system.take_played(), only);
        assert_eq!(system.take_played(), [], "what was read is gone");
    }
}
