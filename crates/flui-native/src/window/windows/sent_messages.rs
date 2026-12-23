//! The owner thread's wait for a raster thread, serving the messages sent
//! to its windows meanwhile (ADR-0305 §9).
//!
//! A DXGI present, resize or release on a raster thread can send a message
//! to the thread the window was made on and block until it is handled, so
//! an owner that waits on the raster thread with a plain wait deadlocks with
//! it. [`SentMessageWait`] is the wait that does not.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Duration;

use windows::Win32::{
    Foundation::HANDLE,
    System::Threading::{CreateEventW, SetEvent},
};

use crate::owner::windows::deadline_wait::{serve_sent_messages, wait_until_sent_message};

/// A wait on an auto-reset event that the other thread sets, ended early by
/// a message sent to the waiting thread, which it handles before it returns.
pub(crate) struct SentMessageWait {
    /// Set by [`notify`](flui_platform::OwnerWait::notify); auto-reset, so a
    /// notification before the wait ends that wait and no later one.
    event: OwnedHandle,
}

impl SentMessageWait {
    /// An unnamed, unsignalled auto-reset event to wait on; `None`, logged,
    /// when the system refused one.
    pub(crate) fn try_new() -> Option<Self> {
        // SAFETY: an unnamed, non-inheritable auto-reset event; no pointers.
        match unsafe { CreateEventW(None, false, false, None) } {
            Ok(event) => Some(Self {
                // SAFETY: a successful `CreateEventW` hands over this unique
                // handle, which `OwnedHandle` closes once.
                event: unsafe { OwnedHandle::from_raw_handle(event.0) },
            }),
            Err(error) => {
                tracing::error!(%error, "failed to create the owner's raster wait event");
                None
            }
        }
    }
}

impl flui_platform::OwnerWait for SentMessageWait {
    fn notify(&self) {
        // SAFETY: `self.event` owns the event, live for the call.
        if let Err(error) = unsafe { SetEvent(HANDLE(self.event.as_raw_handle())) } {
            tracing::error!(%error, "the owner's raster wait could not be ended");
        }
    }

    fn wait(&self, timeout: Duration) {
        let _ended = wait_until_sent_message(HANDLE(self.event.as_raw_handle()), timeout);
        serve_sent_messages();
    }
}
