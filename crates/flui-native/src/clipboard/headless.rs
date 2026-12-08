//! The headless host's clipboard: a [`MemoryClipboard`], one per loop.

use std::rc::Rc;

use crate::host;
use crate::host::{MemoryClipboard, NativeClipboard};
use crate::owner::headless::HeadlessLoop;

impl host::Clipboard<HeadlessLoop> for MemoryClipboard {
    fn clipboard(owner: &HeadlessLoop) -> Rc<dyn NativeClipboard> {
        owner.with_state(|state| Rc::clone(&state.clipboard))
    }
}
