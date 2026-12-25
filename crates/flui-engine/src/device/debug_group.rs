//! Debug groups: the names a GPU capture tool (RenderDoc, PIX, Xcode) shows a
//! frame's passes under, so a capture reads as a tree of the frame, its
//! layers, filters, clip masks and presentation rather than a flat list of
//! passes.
//!
//! # Gate
//!
//! Groups are encoded only when [`ENABLED`]: in a build with
//! `debug_assertions`, or with the crate's `debug-groups` feature, which turns
//! them on in a release build for a profiling capture. wgpu 31 compiles none of
//! a group's cost out. `wgpu-core` copies every encoder-level group's name into
//! a `String` when it is pushed, whatever the instance flags, and unless
//! `InstanceFlags::DISCARD_HAL_LABELS` is set each backend emits it: Direct3D 12
//! converts it to UTF-16 for `BeginEvent`, Metal allocates an `NSString`, OpenGL
//! records it, Vulkan calls `vkCmdBeginDebugUtilsLabelEXT` when the instance
//! enabled `VK_EXT_debug_utils`. Always on, a group would cost allocations per
//! pass per frame with no tool attached. Off, every path below returns before
//! it names anything, so a release build without the feature encodes no group
//! and keeps none of the naming code.
//!
//! # Balance
//!
//! wgpu refuses a command buffer that finishes with a group open ("missing
//! pop"), and a group cannot span two buffers. A group is opened and closed by
//! one owner: `FrameEncoder::with_debug_group` or a [`GroupDepth`] closed by the
//! same caller, and closing a depth closes every group opened inside it, so an
//! early return inside closes with its outer group.
//! `FrameEncoder::split` closes the open groups in the buffer it finishes and
//! opens them again in the next, and `FrameEncoder::finish` closes any group a
//! caught panic left open.

use std::fmt::{self, Write as _};

/// Whether frames carry debug groups: in a build with `debug_assertions` or
/// the `debug-groups` feature. See the module documentation for the cost that
/// decides it.
pub(crate) const ENABLED: bool = cfg!(any(debug_assertions, feature = "debug-groups"));

/// The depth a group was opened at. Closing it closes that group and every
/// group opened inside it.
#[must_use = "a group opened is closed by `FrameEncoder::close_group`"]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GroupDepth(usize);

impl GroupDepth {
    /// No group open: closing it closes every group.
    pub(crate) const ROOT: Self = Self(0);
}

/// One push or pop a [`DebugGroups`] encoded, in order.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GroupEvent {
    Push(String),
    Pop,
}

/// The open debug groups of one `FrameEncoder`.
#[derive(Debug, Default)]
pub(crate) struct DebugGroups {
    /// The names of the open groups, outermost first, then the names of
    /// groups closed by [`Self::close_all`] that [`Self::reopen`] pushes again.
    /// A closed name's `String` is reused by the next group opened at its
    /// depth.
    names: Vec<String>,
    /// How many groups are open on the live encoder.
    depth: usize,
    #[cfg(test)]
    trace: Vec<GroupEvent>,
}

impl DebugGroups {
    /// Opens a group named `name` on `encoder`, inside the groups open now.
    pub(crate) fn open(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        name: impl fmt::Display,
    ) -> GroupDepth {
        let depth = GroupDepth(self.depth);
        if !ENABLED {
            return depth;
        }
        if self.names.len() == self.depth {
            self.names.push(String::new());
        }
        let slot = &mut self.names[self.depth];
        slot.clear();
        write!(slot, "{name}").expect("BUG: a group name's `Display` writes into a `String`");
        encoder.push_debug_group(slot);
        #[cfg(test)]
        self.trace.push(GroupEvent::Push(slot.clone()));
        self.depth += 1;
        depth
    }

    /// Closes on `encoder` every group opened at or inside `depth`; a depth
    /// already closed closes nothing.
    pub(crate) fn close(&mut self, encoder: &mut wgpu::CommandEncoder, depth: GroupDepth) {
        while self.depth > depth.0 {
            encoder.pop_debug_group();
            #[cfg(test)]
            self.trace.push(GroupEvent::Pop);
            self.depth -= 1;
        }
    }

    /// Closes every open group on `encoder`, which is about to finish, and
    /// answers how many [`Self::reopen`] opens again on the encoder that
    /// continues it.
    pub(crate) fn close_all(&mut self, encoder: &mut wgpu::CommandEncoder) -> usize {
        let open = self.depth;
        self.close(encoder, GroupDepth::ROOT);
        open
    }

    /// Opens again on `encoder` the `open` outermost groups
    /// [`Self::close_all`] closed, outermost first.
    pub(crate) fn reopen(&mut self, encoder: &mut wgpu::CommandEncoder, open: usize) {
        debug_assert_eq!(self.depth, 0, "groups reopen on a fresh encoder");
        for name in &self.names[..open] {
            encoder.push_debug_group(name);
            #[cfg(test)]
            self.trace.push(GroupEvent::Push(name.clone()));
        }
        self.depth = open;
    }

    /// Every push and pop encoded so far, in order.
    #[cfg(all(
        test,
        feature = "testing",
        any(debug_assertions, feature = "debug-groups")
    ))]
    pub(crate) fn trace(&self) -> &[GroupEvent] {
        &self.trace
    }
}

/// The groups `trace` opened, each as the path of names from the outermost
/// group to it, in the order they opened; `None` when the trace pops a group
/// it never pushed or leaves one open.
#[cfg(all(
    test,
    feature = "testing",
    any(debug_assertions, feature = "debug-groups")
))]
pub(crate) fn group_paths(trace: &[GroupEvent]) -> Option<Vec<String>> {
    let mut open: Vec<&str> = Vec::new();
    let mut paths = Vec::new();
    for event in trace {
        match event {
            GroupEvent::Push(name) => {
                open.push(name);
                paths.push(open.join("/"));
            }
            GroupEvent::Pop => {
                open.pop()?;
            }
        }
    }
    open.is_empty().then_some(paths)
}

#[cfg(all(
    test,
    feature = "testing",
    any(debug_assertions, feature = "debug-groups")
))]
mod tests {
    use super::{GroupEvent, group_paths};
    use crate::device::encoder::FrameEncoder;

    fn validation_error_of(device: &wgpu::Device, encode: impl FnOnce()) -> Option<wgpu::Error> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        encode();
        pollster::block_on(scope.pop())
    }

    /// A split finishes a buffer with the frame's groups open: they close in
    /// it and open again, outermost first, in the buffer that continues.
    #[test]
    fn a_split_closes_open_groups_and_reopens_them_in_the_next_buffer() {
        let (device, _queue) = crate::tests::support::noop_device_and_queue();
        let mut encoder = FrameEncoder::new(&device, None);
        let error = validation_error_of(&device, || {
            encoder.with_debug_group("frame", |encoder| {
                encoder.with_debug_group("layer", |encoder| {
                    let _position = encoder.split();
                });
            });
        });
        assert!(error.is_none(), "{error:?}");
        assert_eq!(
            encoder.debug_group_trace(),
            [
                GroupEvent::Push("frame".to_owned()),
                GroupEvent::Push("layer".to_owned()),
                GroupEvent::Pop,
                GroupEvent::Pop,
                GroupEvent::Push("frame".to_owned()),
                GroupEvent::Push("layer".to_owned()),
                GroupEvent::Pop,
                GroupEvent::Pop,
            ]
        );
        let error = validation_error_of(&device, || drop(encoder.finish()));
        assert!(error.is_none(), "both buffers finish balanced: {error:?}");
    }

    /// Closing an outer group closes the inner one a caller left open, and a
    /// group still open when the encoder finishes (a panic its caller caught)
    /// is closed by `finish`, so wgpu reports no missing pop.
    #[test]
    fn finish_and_an_outer_close_close_the_groups_left_open_inside() {
        let (device, _queue) = crate::tests::support::noop_device_and_queue();
        let mut encoder = FrameEncoder::new(&device, None);
        let outer = encoder.open_group("outer");
        let _inner = encoder.open_group("inner");
        encoder.close_group(outer);
        assert_eq!(
            group_paths(encoder.debug_group_trace()),
            Some(vec!["outer".to_owned(), "outer/inner".to_owned()]),
            "closing the outer group closed the inner one"
        );
        let _left_open = encoder.open_group("left open");
        assert_eq!(group_paths(encoder.debug_group_trace()), None);
        let error = validation_error_of(&device, || drop(encoder.finish()));
        assert!(error.is_none(), "finish closes the open group: {error:?}");
    }
}
