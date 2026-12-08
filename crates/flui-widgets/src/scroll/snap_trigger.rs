//! [`SnapTrigger`]: the scroll edges a floating header's snap follows, the
//! one trigger [`SliverPersistentHeader`](super::SliverPersistentHeader) and
//! [`SliverFloatingHeader`](super::SliverFloatingHeader) share.
//!
//! The enclosing [`Scrollable`](super::Scrollable) publishes its
//! [`ScrollPosition`] through [`ScrollPositionScope`] and marks scroll
//! activity on it at every gesture edge. The trigger subscribes an activity
//! listener; the listener remembers the last direction a scroll moved in
//! and, on each edge, stamps a fresh epoch onto a [`SnapCommand`] and
//! schedules the header's rebuild through its [`RebuildHandle`]. The rebuilt
//! view carries the command to `update_render_object`, which the floating
//! render object applies once per epoch: the mutation rides the update path,
//! never a listener reaching into the render tree.
//!
//! The listener runs on the UI owner thread and touches nothing but the
//! shared slot and the rebuild handle. It commits the slot before it
//! schedules the rebuild, so a rebuild that runs at once sees the command.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::Subscription;
use flui_objects::{SnapAction, SnapCommand};
use flui_rendering::view::{ScrollDirection, ScrollPosition};
use flui_view::{BuildContextExt as _, LifecycleContext, RebuildHandle, RebuildReason};

use super::scroll_position_scope::ScrollPositionScope;

/// The activity subscription of a floating header on the position of its
/// enclosing scrollable, and the latest command it stamped.
///
/// Outside a [`ScrollPositionScope`] (a header in a viewport of no
/// scrollable) it follows nothing: the header still floats and never snaps.
pub(crate) struct SnapTrigger {
    position: Option<ScrollPosition>,
    listener: Option<Subscription>,
    slot: Rc<Cell<SnapTriggerSlot>>,
}

impl SnapTrigger {
    /// A trigger that follows nothing yet.
    pub(crate) fn new() -> Self {
        Self {
            position: None,
            listener: None,
            slot: Rc::new(Cell::new(SnapTriggerSlot::default())),
        }
    }

    /// Follows the position of the enclosing [`ScrollPositionScope`], with
    /// a dependency on it, so that a scrollable that swaps its controller
    /// reaches the caller's `did_change_dependencies`. The listener moves to
    /// a position that is not the one followed, and is dropped without one.
    pub(crate) fn follow(&mut self, ctx: &dyn LifecycleContext) {
        let position = ctx.depend_on::<ScrollPositionScope, _>(|scope| scope.position().clone());
        let unchanged = match (&self.position, &position) {
            (Some(current), Some(new)) => current.ptr_eq(new),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return;
        }
        drop(self.listener.take());
        self.position = None;
        let Some(position) = position else {
            return;
        };
        // The edges and the direction read on the old position are not the
        // new one's: a scroll the header left mid-way neither hides the
        // new position's first rising edge nor lends its direction to the
        // new position's first settle. The epoch carries on, so a command
        // stamped here is never one the render object has applied.
        let mut trigger = self.slot.get();
        trigger.restart(position.is_scrolling(), position.user_scroll_direction());
        self.slot.set(trigger);
        let rebuild: RebuildHandle = ctx.rebuild_handle();
        let slot = Rc::clone(&self.slot);
        let observed = position.clone();
        let listener = position.add_activity_listener(Rc::new(move || {
            let mut trigger = slot.get();
            let changed =
                trigger.on_activity(observed.is_scrolling(), observed.user_scroll_direction());
            slot.set(trigger);
            if changed {
                rebuild.schedule(RebuildReason::AnimationTick);
            }
        }));
        self.position = Some(position);
        self.listener = Some(listener);
    }

    /// The command the next build carries, `None` before the first edge.
    pub(crate) fn pending(&self) -> Option<SnapCommand> {
        self.slot.get().pending
    }

    /// Drops the listener and lets go of the position.
    pub(crate) fn dispose(&mut self) {
        drop(self.listener.take());
        self.position = None;
    }
}

/// Owner-local scroll edges and their latest command.
#[derive(Clone, Copy, Default)]
pub(crate) struct SnapTriggerSlot {
    /// The last direction observed while scrolling, other than idle: what
    /// the scroll that just ended was doing. Kept here because ending the
    /// scroll resets the position's own direction to idle before listeners
    /// run.
    last_direction: Option<ScrollDirection>,
    /// Whether the previous notification observed an active scroll: what
    /// turns a level (`is_scrolling`) into the two edges.
    was_scrolling: bool,
    /// The epoch of the last [`SnapCommand`] stamped.
    epoch: u64,
    /// The command the next build carries, `None` until the first edge.
    pending: Option<SnapCommand>,
}

impl SnapTriggerSlot {
    /// Starts reading a newly followed position, which is scrolling or
    /// not and has the user `direction` it reports now: the edges and the
    /// direction kept from the position followed before are dropped, and
    /// the epoch is kept. A position already scrolling stamps a stop: a
    /// snap the old position's scroll started yields to the new one's
    /// scroll as it would to its rising edge, which this read has passed.
    fn restart(&mut self, is_scrolling: bool, direction: ScrollDirection) {
        self.was_scrolling = is_scrolling;
        self.last_direction =
            (is_scrolling && direction != ScrollDirection::Idle).then_some(direction);
        if is_scrolling {
            self.stamp(SnapAction::Stop);
        }
    }

    /// Reads one activity notification; returns whether it stamped a new
    /// command.
    fn on_activity(&mut self, is_scrolling: bool, direction: ScrollDirection) -> bool {
        let was_scrolling = std::mem::replace(&mut self.was_scrolling, is_scrolling);
        let action = if is_scrolling {
            if direction != ScrollDirection::Idle {
                self.last_direction = Some(direction);
            }
            if was_scrolling {
                // A change of direction mid-scroll is no edge.
                return false;
            }
            // A new scroll began: a snap in flight yields to it at once.
            SnapAction::Stop
        } else {
            // Scrolling ended: the position's own direction is already
            // reset, so the kept one is the scroll that ended. None kept (a
            // programmatic jump) is no snap: snapping follows user scrolls.
            let Some(direction) = self.last_direction.take() else {
                return false;
            };
            SnapAction::Settle(direction)
        };
        self.stamp(action)
    }

    /// Makes `action` the pending command under the next epoch; returns
    /// whether it did. At an exhausted epoch nothing is stamped, and the
    /// last command stays pending.
    fn stamp(&mut self, action: SnapAction) -> bool {
        let Some(epoch) = self.epoch.checked_add(1) else {
            return false;
        };
        self.epoch = epoch;
        self.pending = Some(SnapCommand { epoch, action });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{ScrollDirection, SnapAction, SnapCommand, SnapTriggerSlot};

    // The private seed reaches the otherwise unreachable identity boundary.
    #[test]
    fn exhausted_snap_epochs_never_reissue_a_command() {
        let mut slot = SnapTriggerSlot {
            epoch: u64::MAX - 1,
            ..SnapTriggerSlot::default()
        };
        assert!(slot.on_activity(true, ScrollDirection::Forward));
        let final_command = Some(SnapCommand {
            epoch: u64::MAX,
            action: SnapAction::Stop,
        });
        assert_eq!(slot.pending, final_command);
        for direction in [ScrollDirection::Forward, ScrollDirection::Reverse] {
            assert!(!slot.on_activity(false, ScrollDirection::Idle));
            assert!(!slot.on_activity(true, direction));
            assert_eq!(slot.pending, final_command);
        }
    }
}
