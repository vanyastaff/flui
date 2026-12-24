//! The handles a window is exported under for the portal requests that name it.

use std::sync::{Arc, Weak};

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{PortalParent, PortalParentAnswer};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exported_v2::{self, ZxdgExportedV2};

use crate::owner::linux::wayland::WaylandState;

/// One export a portal request waits for: who hears the handle, the
/// connection its release is sent on, and the window's exports it joins.
pub(crate) struct PendingExport {
    pub(super) answer: CrossThreadMutex<Option<PortalParentAnswer>>,
    pub(super) connection: Connection,
    pub(super) exports: Arc<CrossThreadMutex<Exports>>,
}

/// The exports of one window that requests still hold, and whether the
/// window closed: its close releases every one, whoever holds its
/// parent, so no export outlives the toplevel it names.
#[derive(Default)]
pub(crate) struct Exports {
    closed: bool,
    held: Vec<Weak<ExportCell>>,
}

impl Exports {
    /// The window closed: release every export still held.
    pub(super) fn close(exports: &CrossThreadMutex<Self>) {
        let held = {
            let mut exports = exports.lock();
            exports.closed = true;
            std::mem::take(&mut exports.held)
        };
        for cell in held.iter().filter_map(Weak::upgrade) {
            cell.release();
        }
    }
}

/// One export, released once: by the request's end or the window's.
struct ExportCell {
    exported: CrossThreadMutex<Option<ZxdgExportedV2>>,
    connection: Connection,
}

impl ExportCell {
    /// Destroy the export unless that happened already, and send it at
    /// once: the request may end off the owner thread, where no loop turn
    /// flushes after it; a connection that failed has nothing to send.
    fn release(&self) {
        let exported = self.exported.lock().take();
        if let Some(exported) = exported {
            exported.destroy();
            let _ = self.connection.flush();
        }
    }
}

/// An export a portal request holds, released when the request drops its
/// parent, on whichever thread it ends.
struct HeldExport(Arc<ExportCell>);

impl Drop for HeldExport {
    fn drop(&mut self) {
        self.0.release();
    }
}
impl Dispatch<ZxdgExportedV2, Arc<PendingExport>> for WaylandState {
    /// The handle answers the request that asked for the export, and the
    /// answer holds the export from then on. An answer nobody waits for
    /// any more (the owner retired) drops it, which releases the export.
    fn event(
        _: &mut Self,
        exported: &ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        pending: &Arc<PendingExport>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let zxdg_exported_v2::Event::Handle { handle } = event else {
            return;
        };
        let cell = Arc::new(ExportCell {
            exported: CrossThreadMutex::new(Some(exported.clone())),
            connection: pending.connection.clone(),
        });
        // Taken out before it is answered: answering runs no code of the
        // request's, but the lock is still released first.
        let answer = pending.answer.lock().take();
        let window_open = {
            let mut exports = pending.exports.lock();
            if !exports.closed {
                exports.held.retain(|held| held.strong_count() > 0);
                exports.held.push(Arc::downgrade(&cell));
            }
            !exports.closed
        };
        match answer {
            Some(answer) if window_open => {
                let held = HeldExport(cell);
                answer.answer(PortalParent::wayland(&handle, held));
            }
            // The window closed before the compositor named the export:
            // it names nothing.
            Some(answer) => {
                cell.release();
                answer.answer(PortalParent::none());
            }
            // The protocol sends one handle; a second has no request.
            None => cell.release(),
        }
    }
}
