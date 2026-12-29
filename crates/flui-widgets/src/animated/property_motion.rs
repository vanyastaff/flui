//! Independently interruptible optional properties sharing one builder channel.

use std::rc::Rc;

use flui_animation::{
    AnimatedValue, AnimatedValueView, AnimationError, MotionSpec, MotionUpdate, MotionValue, Vsync,
    VsyncUpdate,
};
use flui_foundation::{ChangeNotifier, Listenable, Subscription};

/// An owner named `label` in animation diagnostics whose changes notify
/// `notifications`.
pub(super) fn observed_property<T: MotionValue + 'static>(
    label: &'static str,
    initial: T,
    motion: MotionSpec,
    notifications: &Rc<ChangeNotifier>,
    vsync: Option<&Vsync>,
) -> Result<(AnimatedValue<T>, flui_foundation::Subscription), AnimationError> {
    let owner = AnimatedValue::builder(initial, motion)
        .debug_label(label)
        .build_on(vsync)?;
    let relay = relay_to(notifications, &owner.animation());
    Ok((owner, relay))
}

/// Hands each notification of `value` on to `notifications`, until the subscription is dropped.
pub(super) fn relay_to<T: MotionValue + 'static>(
    notifications: &Rc<ChangeNotifier>,
    value: &AnimatedValueView<T>,
) -> Subscription {
    let weak = Rc::downgrade(notifications);
    value.listen_with_recovery(Rc::new(move |recovery| {
        if let Some(notifications) = weak.upgrade() {
            notifications.notify_listeners_with_recovery(recovery);
        }
    }))
}

#[derive(Debug)]
pub(super) struct PropertyMotion<T: MotionValue + 'static> {
    /// The diagnostics label of every owner this property creates.
    label: &'static str,
    owner: Option<AnimatedValue<T>>,
    /// The owner's-relay subscription, living beside the owner.
    relay: Option<flui_foundation::Subscription>,
}

impl<T: MotionValue + 'static> PropertyMotion<T> {
    pub(super) fn try_new(
        label: &'static str,
        initial: Option<T>,
        motion: MotionSpec,
        notifications: &Rc<ChangeNotifier>,
        vsync: Option<&Vsync>,
    ) -> Result<Self, AnimationError> {
        let (owner, relay) = initial
            .map(|initial| observed_property(label, initial, motion, notifications, vsync))
            .transpose()?
            .map_or_else(|| (None, None), |(owner, relay)| (Some(owner), Some(relay)));
        Ok(Self {
            label,
            owner,
            relay,
        })
    }

    pub(super) fn stage_binding<'owners>(
        &'owners mut self,
        update: &mut VsyncUpdate<'owners>,
        vsync: Option<&Vsync>,
    ) {
        if let Some(owner) = &mut self.owner {
            update.rebind(owner, vsync);
        }
    }

    pub(super) fn stage<'owners>(
        &'owners mut self,
        update: &mut MotionUpdate<'owners>,
        target: Option<T>,
        motion: MotionSpec,
        notifications: &Rc<ChangeNotifier>,
        vsync: Option<&Vsync>,
    ) -> Result<(), AnimationError> {
        let label = self.label;
        match (&mut self.owner, target) {
            (Some(owner), Some(target)) => {
                update.retarget(owner, target, motion)?;
            }
            (owner @ None, Some(target)) => {
                // Appearing properties have no previous value to interpolate.
                let mut next = Self::try_new(label, Some(target), motion, notifications, vsync)?;
                self.relay = next.relay.take();
                update.replace(owner, next.owner);
            }
            (owner, None) => {
                if owner.is_some() {
                    drop(self.relay.take());
                    update.replace(owner, None);
                }
            }
        }
        Ok(())
    }

    pub(super) fn animation(&self) -> Option<AnimatedValueView<T>> {
        self.owner.as_ref().map(AnimatedValue::animation)
    }

    pub(super) fn stage_restart<'owners>(
        &'owners mut self,
        update: &mut MotionUpdate<'owners>,
        origin: T,
        target: T,
        motion: MotionSpec,
    ) -> Result<(), AnimationError> {
        let owner = self
            .owner
            .as_mut()
            .expect("BUG: restarting motion has an existing endpoint");
        update.restart(owner, origin, target, motion)
    }

    pub(super) fn stage_disposal<'owners>(&'owners mut self, update: &mut MotionUpdate<'owners>) {
        if self.owner.is_some() {
            update.replace(&mut self.owner, None);
        }
    }
}
