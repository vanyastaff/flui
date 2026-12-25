//! What the Simulator's Metal device answers where a phone's would say no.

use std::mem;
use std::ptr;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Imp, Sel};
use objc2::sel;

#[link(name = "Metal", kind = "framework")]
unsafe extern "C-unwind" {
    /// A device the caller owns, or null.
    fn MTLCreateSystemDefaultDevice() -> *mut AnyObject;
}

/// `-[MTLDevice newIndirectCommandBufferWithDescriptor:maxCommandCount:options:]`,
/// whose nil says that the device made none.
type NewIndirectCommandBuffer =
    extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, usize, usize) -> *mut AnyObject;

extern "C-unwind" fn no_indirect_command_buffer(
    _device: *mut AnyObject,
    _selector: Sel,
    _descriptor: *mut AnyObject,
    _max_command_count: usize,
    _options: usize,
) -> *mut AnyObject {
    ptr::null_mut()
}

/// Makes the Simulator's device decline an indirect command buffer instead of
/// ending the process.
///
/// `wgpu-hal` 31.0.1 asks for one each time it opens a device, to learn whether
/// the GPU runs them, and takes nil for no. The Simulator has none and asserts
/// (<https://github.com/gfx-rs/wgpu/issues/11504>), so no application would
/// reach its first frame. The release of wgpu that leaves the Simulator out of
/// the question takes this function with it.
pub(crate) fn decline_indirect_command_buffers() {
    // SAFETY: the function takes nothing, and `from_raw` takes over the one
    // reference it hands out.
    let Some(device) = (unsafe { Retained::from_raw(MTLCreateSystemDefaultDevice()) }) else {
        tracing::warn!("the Simulator gives no Metal device");
        return;
    };
    let selector = sel!(newIndirectCommandBufferWithDescriptor:maxCommandCount:options:);
    let Some(method) = device.class().instance_method(selector) else {
        tracing::warn!(
            "the Simulator's Metal device makes no indirect command buffers by this name: Metal \
             may end the process when wgpu asks for one"
        );
        return;
    };
    let decline: NewIndirectCommandBuffer = no_indirect_command_buffer;
    // SAFETY: `NewIndirectCommandBuffer` is the method's signature, which `Imp`
    // erases and every caller restores. The protocol lets the method return nil,
    // so no caller may count on a buffer.
    unsafe {
        method.set_implementation(mem::transmute::<NewIndirectCommandBuffer, Imp>(decline));
    }
}
