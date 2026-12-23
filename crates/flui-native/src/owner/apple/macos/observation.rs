//! One observer on a notification centre, removed on drop.
//!
//! The notification centres are the owner's: one centre tells several
//! features (the preferences, the lifecycle) what AppKit posts, and each
//! registers what it hears through an observation of its own.

use std::ptr::NonNull;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSNotificationName, NSObjectProtocol,
};

use crate::owner::panic_boundary::{AfterPanic, os_entry};

pub(crate) struct Observation {
    center: Retained<NSNotificationCenter>,
    token: Retained<ProtocolObject<dyn NSObjectProtocol>>,
    /// Cleared on drop, so a delivery already under way finds the source gone.
    active: Arc<AtomicBool>,
}

impl Observation {
    /// Run `handler` for each `name` that `center` posts, on the posting
    /// thread: the main thread for the workspace, application and distributed
    /// centres, and possibly another for the default centre, which is why the
    /// handler must be `Send + Sync`. The handler runs inside the block's
    /// `os_entry`, which meets a panic of it with `after_panic`: the caller's
    /// choice, since what a panic leaves depends on whose code the handler
    /// runs.
    pub(crate) fn new(
        center: Retained<NSNotificationCenter>,
        name: &NSNotificationName,
        after_panic: AfterPanic<(), ()>,
        handler: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let active = Arc::new(AtomicBool::new(true));
        let block = {
            let active = Arc::clone(&active);
            RcBlock::new(move |_: NonNull<NSNotification>| {
                // `AfterPanic` is not `Copy`; its answer is a plain `fn`,
                // copied for each delivery.
                let after_panic = match &after_panic {
                    AfterPanic::Answer(answer) => AfterPanic::Answer(*answer),
                    AfterPanic::Abort => AfterPanic::Abort,
                };
                os_entry("a notification observer", (), after_panic, || {
                    if active.load(Ordering::Acquire) {
                        handler();
                    }
                });
            })
        };
        // SAFETY: no object filter and no queue, so the block runs on the
        // posting thread; it ignores its argument and captures only an atomic
        // and the handler, both sound on any thread (`Send + Sync`).
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
        };
        Self {
            center,
            token,
            active,
        }
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        self.active.store(false, Ordering::Release);
        let token: &ProtocolObject<dyn NSObjectProtocol> = &self.token;
        // SAFETY: `token` is the exact observer this centre returned when it
        // was registered.
        unsafe {
            self.center.removeObserver(token.as_ref());
        }
    }
}
