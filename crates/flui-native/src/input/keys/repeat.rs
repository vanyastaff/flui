//! The key repeat a system leaves to its client: a held key that repeats does
//! so after the delay, then at the rate, until it is released, another key is
//! pressed, or the keyboard leaves the window.
//!
//! A Wayland compositor tells the delay and the rate
//! (`wl_keyboard.repeat_info`), or on a keyboard older than that (version 4)
//! nothing, which repeats at [`UNTOLD`]. UIKit tells one press of a held key
//! and repeats only what its own keyboard types.

#![forbid(unsafe_code)]

use std::num::NonZeroU32;
use std::time::Duration;

use web_time::Instant;

/// The fastest repeat honoured. Desktops offer up to some 100 repeats a
/// second; a thousand is past anything a display shows or a user can
/// stop in time, so a faster rate from a compositor is a fault, and
/// taken as this.
pub const MAX_RATE: u32 = 1_000;
/// The shortest interval between two repeats, so the loop never repeats
/// on every turn.
pub const MIN_INTERVAL: Duration = Duration::from_millis(1);

/// The `wl_keyboard` version from which the compositor tells the repeat
/// (`repeat_info`).
pub(crate) const TOLD_SINCE: u32 = 4;

/// The repeat of a keyboard whose compositor never tells one: 25 a second
/// after 600 ms, the X server's rate and about its delay, which
/// smithay-client-toolkit takes as well.
pub const UNTOLD: RepeatSettings = RepeatSettings {
    rate: NonZeroU32::new(25),
    delay: Duration::from_millis(600),
};

/// A keyboard's repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatSettings {
    /// Repeats a second; `None` where repeat is off.
    pub rate: Option<NonZeroU32>,
    /// How long a key is held before its first repeat.
    pub delay: Duration,
}

impl RepeatSettings {
    /// The settings of a `wl_keyboard.repeat_info` of `rate` repeats a
    /// second after `delay` milliseconds: a rate of zero or less turns
    /// repeat off, and a negative delay is none (the largest `i32` is
    /// some 24 days).
    #[must_use]
    pub fn told(rate: i32, delay: i32) -> Self {
        Self {
            rate: u32::try_from(rate).ok().and_then(NonZeroU32::new),
            delay: Duration::from_millis(u64::try_from(delay).unwrap_or(0)),
        }
    }
}

/// The interval between repeats at `rate` a second, within
/// [`MAX_RATE`] and [`MIN_INTERVAL`].
#[must_use]
pub fn interval(rate: u32) -> Duration {
    (Duration::from_secs(1) / rate.clamp(1, MAX_RATE)).max(MIN_INTERVAL)
}

/// The held key's repeat.
#[derive(Debug, Clone, Default)]
pub struct KeyRepeat {
    /// The delay before the first repeat and the interval after it;
    /// `None` when the compositor turned repeat off.
    timing: Option<(Duration, Duration)>,
    /// The key held and when it next repeats.
    held: Option<(u32, Instant)>,
}

impl KeyRepeat {
    /// Repeat as `settings` say; repeat turned off stops the key held.
    pub fn configure(&mut self, settings: RepeatSettings) {
        self.timing = settings
            .rate
            .map(|rate| (settings.delay, interval(rate.get())));
        if self.timing.is_none() {
            self.held = None;
        }
    }

    /// The key `code` went down at `now`: it repeats when `repeats` (the
    /// keymap says so) and repeat is on. Any other key held stops.
    pub fn press(&mut self, code: u32, repeats: bool, now: Instant) {
        self.held = match self.timing {
            Some((delay, _)) if repeats => now.checked_add(delay).map(|at| (code, at)),
            _ => None,
        };
    }

    /// The key `code` came up: it stops if it was the one repeating.
    pub fn release(&mut self, code: u32) {
        if self.held.is_some_and(|(held, _)| held == code) {
            self.held = None;
        }
    }

    /// Stop: the keyboard left the window, or its keymap changed.
    pub fn stop(&mut self) {
        self.held = None;
    }

    /// When the held key next repeats.
    #[must_use]
    pub fn due(&self) -> Option<Instant> {
        self.held.map(|(_, at)| at)
    }

    /// The key that repeats at `now`, if one is due. A loop that ran late
    /// repeats once, not once per interval it missed.
    pub fn take_due(&mut self, now: Instant) -> Option<u32> {
        let (_, interval) = self.timing?;
        let (code, at) = self.held.as_mut()?;
        if *at > now {
            return None;
        }
        *at += interval;
        if *at <= now {
            *at = now + interval;
        }
        Some(*code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A held key repeats after the delay and then at the rate; a late
    /// loop repeats it once; its release, another key or repeat turned
    /// off stops it.
    #[test]
    fn a_held_key_repeats_after_its_delay_at_its_rate() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut repeat = KeyRepeat::default();
        repeat.configure(RepeatSettings::told(25, 600));
        repeat.press(30, true, start);
        assert_eq!(repeat.due(), Some(start + ms(600)));
        assert_eq!(repeat.take_due(start + ms(599)), None, "before the delay");
        assert_eq!(repeat.take_due(start + ms(600)), Some(30));
        assert_eq!(repeat.due(), Some(start + ms(640)), "then every 40 ms");
        assert_eq!(repeat.take_due(start + ms(900)), Some(30), "late");
        assert_eq!(repeat.due(), Some(start + ms(940)), "once, not seven times");
        repeat.release(31);
        assert!(repeat.due().is_some(), "another key's release");
        repeat.release(30);
        assert_eq!(repeat.due(), None, "its own release");

        repeat.press(30, false, start);
        assert_eq!(repeat.due(), None, "a key the keymap does not repeat");
        repeat.press(30, true, start);
        repeat.press(31, false, start);
        assert_eq!(repeat.due(), None, "another key pressed");
        repeat.press(30, true, start);
        repeat.configure(RepeatSettings::told(0, 600));
        assert_eq!(repeat.due(), None, "repeat turned off");
        repeat.press(30, true, start);
        assert_eq!(repeat.due(), None, "off until turned on");
    }

    /// A compositor's rate past any keyboard's is held to the fastest
    /// repeat honoured: the interval never reaches zero, so a held key
    /// due now is not due again on the next turn, and the loop sleeps
    /// between repeats. A negative delay is none; the largest is kept.
    #[test]
    fn a_compositor_rate_cannot_spin_the_loop() {
        let start = Instant::now();
        let mut repeat = KeyRepeat::default();
        repeat.configure(RepeatSettings::told(i32::MAX, 0));
        repeat.press(30, true, start);
        assert_eq!(repeat.take_due(start), Some(30));
        let next = repeat.due().expect("still held");
        assert!(
            next >= start + MIN_INTERVAL,
            "the next repeat is {:?} after this one",
            next - start
        );
        assert_eq!(repeat.take_due(start), None, "not due again at once");
        assert_eq!(interval(u32::MAX), Duration::from_millis(1));
        assert_eq!(interval(25), Duration::from_millis(40));

        repeat.configure(RepeatSettings::told(25, -5));
        repeat.press(30, true, start);
        assert_eq!(repeat.due(), Some(start), "a negative delay is none");
        repeat.configure(RepeatSettings::told(25, i32::MAX));
        repeat.press(30, true, start);
        assert!(
            repeat.due().is_some_and(|due| due > start),
            "the longest delay"
        );
    }
}
