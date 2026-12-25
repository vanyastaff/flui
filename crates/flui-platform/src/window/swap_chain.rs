//! What a presenter says of a swap chain it made, so that the window's host can
//! start each frame by what the chain holds (ADR-0495, ADR-0514).

use flui_foundation::{FrameLatency, PresentedMode};

/// A swap chain about to make its first present
/// ([`SurfaceTarget::swap_chain_notify`](crate::SurfaceTarget::swap_chain_notify)).
#[derive(Debug)]
#[non_exhaustive]
pub struct NewSwapChain {
    /// How many presents it holds between the application and the screen.
    pub latency: FrameLatency,
    /// The chain's own word that it takes another present, where the presenter
    /// left that wait to the host
    /// ([`DisplayConnection::waits_for_room`](crate::DisplayConnection::waits_for_room))
    /// and the chain gives it.
    pub room: Option<RoomSignal>,
    /// The mode its presents are made in. The renderer spaces the frames of a
    /// chain whose presents wait for no refresh
    /// ([`PresentedMode::waits_for_refresh`]).
    pub mode: PresentedMode,
}

impl NewSwapChain {
    /// A swap chain holding `latency` presents, whose room the host reads from
    /// what it hears of the presents itself.
    #[must_use]
    pub const fn new(latency: FrameLatency) -> Self {
        Self {
            latency,
            room: None,
            mode: PresentedMode::Fifo,
        }
    }

    /// Its presents are made in `mode`, and not in `Fifo`.
    #[must_use]
    pub fn presented_in(mut self, mode: PresentedMode) -> Self {
        self.mode = mode;
        self
    }

    /// The host waits for `room` before each frame it starts.
    #[must_use]
    pub fn room(mut self, room: RoomSignal) -> Self {
        self.room = Some(room);
        self
    }
}

/// A swap chain's signal that it takes another present: DXGI's frame-latency
/// waitable object, on Windows. No value exists elsewhere.
///
/// It counts: each wait it satisfies takes the room of one present, and the
/// chain gives one back as a present leaves it. So a host waits once per
/// present, and once more for a present it did not wait for.
#[derive(Debug)]
pub struct RoomSignal(
    #[cfg(windows)] std::os::windows::io::OwnedHandle,
    #[cfg(not(windows))] std::convert::Infallible,
);

#[cfg(windows)]
impl RoomSignal {
    /// The signal of the swap chain whose `GetFrameLatencyWaitableObject`
    /// gave `waitable`, or a duplicate of that handle.
    #[must_use]
    pub const fn from_waitable(waitable: std::os::windows::io::OwnedHandle) -> Self {
        Self(waitable)
    }

    /// The handle to wait on.
    #[must_use]
    pub fn into_waitable(self) -> std::os::windows::io::OwnedHandle {
        self.0
    }
}
