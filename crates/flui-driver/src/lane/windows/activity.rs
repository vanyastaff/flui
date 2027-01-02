//! How the Windows lane tells the person's input from its own.
//!
//! The guard watches three streams on a thread of its own (`guard`): the low-level mouse and
//! keyboard hooks (`WH_MOUSE_LL`, `WH_KEYBOARD_LL`), which see every mouse and key event before
//! any window does, and raw input from the touch and pen digitizers. An event is the lane's own
//! only when it carries both marks the lane put on it:
//!
//! - the OS's `LLMHF_INJECTED` / `LLKHF_INJECTED` flag, which input from a device never has;
//! - [`LANE_TAG`] as its extra information, which the lane writes into every event it sends, so
//!   input another program injects (a second `SendInput` caller, a remote-control tool) is the
//!   person's too, as far as the run is concerned.
//!
//! A screen reader makes one exception, for keys. NVDA takes each key it has a command for and sends
//! it on itself, without the tag, once the command has run; so while a screen reader says that it
//! runs, an injected key is taken for the lane's when the lane sent that same key before
//! ([`LaneKeys`]), and so is `READERS_MASK`, which NVDA presses between the two. Another program
//! that injects one of those keys meanwhile is not told apart. Any other injected key, and every key
//! from a device, stays the person's.
//!
//! A mouse event Windows promotes from touch or pen carries the pointer signature instead of the
//! tag, whether the lane's synthetic device or a digitizer sent the contact, so the mouse hook does
//! not judge it: the pointer source check does. Touch and pen arrive as raw input that names the device
//! it came from. The synthetic device the lane injects through is one of those, so the lane notes the
//! handle of each it makes ([`LaneDevices`]), and any other device is the person's. Raw input that names
//! no device is injected.

use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};

/// What the lane writes into every event it sends (`dwExtraInfo`): `FLUI` in ASCII.
pub const LANE_TAG: usize = 0x464C_5549;

/// The virtual key NVDA presses after a command whose modifiers mean something by themselves (Alt,
/// the Windows key, Control with Shift), so that letting them go opens no menu and switches no
/// keyboard layout (`VK_NONE` in its `winUser`). No keyboard has a key with this code.
const READERS_MASK: u8 = 0xFF;

/// The signature Windows writes into a mouse message it promotes from touch or pen input
/// (`MI_WP_SIGNATURE`), in the extra information's upper 24 bits.
const PROMOTED_SIGNATURE: usize = 0xFF51_5700;
const PROMOTED_MASK: usize = 0xFFFF_FF00;

/// What a mouse event did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MouseMotion {
    /// The pointer moved.
    Move,
    /// A button went down or up.
    Button,
    /// The wheel turned.
    Wheel,
}

/// Who sent raw input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Sender {
    /// It names no device: injected input, since a touch screen and a pen name themselves.
    Unnamed,
    /// A synthetic device the lane made.
    Lane,
    /// Any other device.
    Device,
}

/// One event the guard saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GuardEvent {
    /// From the low-level mouse hook.
    Mouse {
        /// What it did.
        motion: MouseMotion,
        /// `LLMHF_INJECTED`.
        injected: bool,
        /// `dwExtraInfo`.
        extra: usize,
    },
    /// From the low-level keyboard hook.
    Key {
        /// The virtual key.
        key: u8,
        /// `LLKHF_INJECTED`.
        injected: bool,
        /// `dwExtraInfo`.
        extra: usize,
    },
    /// Raw input from a touch or pen digitizer.
    Digitizer {
        /// A pen rather than touch.
        pen: bool,
        /// Who sent it.
        sender: Sender,
    },
}

/// The synthetic pointer devices the lane made, each by the handle Windows gives it, which raw input
/// from it names too. The lane writes them, the watching thread reads them.
#[derive(Debug, Clone, Default)]
pub struct LaneDevices(Arc<[AtomicIsize; 2]>);

impl LaneDevices {
    /// None made.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The lane's touch device, or its pen, is `device` from now on.
    pub fn made(&self, pen: bool, device: isize) {
        self.0[usize::from(pen)].store(device, Ordering::Release);
    }

    /// Who sends raw input that names `device`; a null handle names none.
    #[must_use]
    pub fn sender(&self, device: isize) -> Sender {
        if device == 0 {
            Sender::Unnamed
        } else if self
            .0
            .iter()
            .any(|own| own.load(Ordering::Acquire) == device)
        {
            Sender::Lane
        } else {
            Sender::Device
        }
    }
}

/// The one device of `after` that is not in `before`: the one just made. None where nothing came, and
/// none where several did, since one of them is the person's. A digitizer that comes alone, before the
/// one just made, is not told apart from it.
#[must_use]
pub fn lone_arrival(before: &[isize], after: &[isize]) -> Option<isize> {
    let mut arrived = after.iter().filter(|device| !before.contains(device));
    let first = arrived.next()?;
    arrived.next().is_none().then_some(*first)
}

/// The keys the lane sent while a guard watched, as the keyboard hook saw them: the ones a screen
/// reader may send on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaneKeys([u128; 2]);

impl LaneKeys {
    /// None sent.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn holds(self, key: u8) -> bool {
        self.0[usize::from(key >> 7)] & (1 << (key & 0x7F)) != 0
    }

    /// What `guard_event` was, for people, when it is not the lane's own; `None` for the lane's
    /// own, whose keys it keeps, and for what a screen reader sends on of them (`screen_reader`:
    /// one says that it runs).
    pub fn foreign(
        &mut self,
        guard_event: GuardEvent,
        screen_reader: bool,
    ) -> Option<&'static str> {
        match guard_event {
            GuardEvent::Mouse {
                motion,
                injected,
                extra,
            } => {
                // A promoted pointer contact is judged by where its contact came from, not here.
                let promoted = extra & PROMOTED_MASK == PROMOTED_SIGNATURE;
                let ours = promoted || (injected && extra == LANE_TAG);
                (!ours).then_some(match motion {
                    MouseMotion::Move => "a mouse move",
                    MouseMotion::Button => "a mouse button",
                    MouseMotion::Wheel => "a turn of the wheel",
                })
            }
            GuardEvent::Key {
                key,
                injected,
                extra,
            } => {
                if injected && extra == LANE_TAG {
                    self.0[usize::from(key >> 7)] |= 1 << (key & 0x7F);
                }
                let sent_on = screen_reader && (key == READERS_MASK || self.holds(key));
                let ours = injected && (extra == LANE_TAG || sent_on);
                (!ours).then_some("a key press")
            }
            GuardEvent::Digitizer { pen, sender } => {
                (sender == Sender::Device).then_some(if pen { "a pen" } else { "a touch" })
            }
        }
    }
}

/// Whether `guard_event` is an event the lane sent through `SendInput` coming back through the
/// hook: proof the hook still sees the lane's input, and with it the person's.
#[must_use]
pub fn is_echo(guard_event: GuardEvent) -> bool {
    match guard_event {
        GuardEvent::Mouse {
            injected, extra, ..
        }
        | GuardEvent::Key {
            injected, extra, ..
        } => injected && extra == LANE_TAG,
        GuardEvent::Digitizer { .. } => false,
    }
}
