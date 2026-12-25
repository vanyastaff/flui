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
    answer: CrossThreadMutex<Option<PortalParentAnswer>>,
    connection: Connection,
    exports: Arc<CrossThreadMutex<Exports>>,
    /// The toplevel it names ([`Exports::toplevel`]).
    toplevel: Arc<()>,
}

impl PendingExport {
    /// An export of the toplevel the window has now.
    pub(super) fn new(
        answer: PortalParentAnswer,
        connection: Connection,
        exports: Arc<CrossThreadMutex<Exports>>,
    ) -> Self {
        let toplevel = Arc::clone(&exports.lock().toplevel);
        Self {
            answer: CrossThreadMutex::new(Some(answer)),
            connection,
            exports,
            toplevel,
        }
    }
}

/// The exports of one window's toplevel that requests still hold. The
/// window releases every one before it destroys the toplevel, whoever holds
/// its parent, so no export outlives the toplevel it names.
#[derive(Default)]
pub(crate) struct Exports {
    /// Stands for the toplevel the window has, or is given next, told from the ones
    /// before by its address: an export on its way keeps the one it asked for.
    toplevel: Arc<()>,
    held: Vec<Weak<ExportCell>>,
}

impl Exports {
    /// The window's toplevel goes: release every export still held, and have
    /// one still on its way name nothing.
    pub(super) fn release(exports: &CrossThreadMutex<Self>) {
        let held = {
            let mut exports = exports.lock();
            exports.toplevel = Arc::default();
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
        let names_a_toplevel = {
            let mut exports = pending.exports.lock();
            let stands = Arc::ptr_eq(&exports.toplevel, &pending.toplevel);
            if stands {
                exports.held.retain(|held| held.strong_count() > 0);
                exports.held.push(Arc::downgrade(&cell));
            }
            stands
        };
        match answer {
            Some(answer) if names_a_toplevel => {
                let held = HeldExport(cell);
                answer.answer(PortalParent::wayland(&handle, held));
            }
            // The window closed or hid before the compositor named the export:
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
