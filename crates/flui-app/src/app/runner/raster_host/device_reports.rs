//! The report of the device the loop's executor draws on, as the
//! application's handle reads it from any thread
//! ([`AppHandle::device_report`](crate::AppHandle::device_report)).

use std::sync::Arc;

use flui_engine::{device::DeviceReport, executor::DeviceReportReader};
use flui_foundation::sync::CrossThreadMutex;

/// Where the raster host puts the reader of the executor it placed, and
/// takes it back when it retires that executor. It outlives every executor
/// of the loop, so a handle made before the first window reads the device
/// the first window placed.
#[derive(Clone, Default)]
pub(crate) struct DeviceReports {
    placed: Arc<CrossThreadMutex<Option<DeviceReportReader>>>,
}

impl DeviceReports {
    /// Read the device of the executor `reader` reads from now on.
    pub(super) fn place(&self, reader: DeviceReportReader) {
        let replaced = self.placed.lock().replace(reader);
        drop(replaced);
    }

    /// Read no device: the executor was retired.
    pub(super) fn clear(&self) {
        let cleared = self.placed.lock().take();
        drop(cleared);
    }

    /// The device the placed executor draws on; `None` before an executor
    /// is placed, while its device is lost and once it stopped.
    #[cfg_attr(
        any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
        expect(
            dead_code,
            reason = "only the desktop loop has an application handle to ask"
        )
    )]
    pub(crate) fn current(&self) -> Option<DeviceReport> {
        // The reader is cloned out, so the executor's record is locked with
        // this one released.
        let reader = self.placed.lock().clone()?;
        reader.current()
    }
}

impl std::fmt::Debug for DeviceReports {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceReports").finish_non_exhaustive()
    }
}
