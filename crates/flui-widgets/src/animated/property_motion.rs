//! Independently interruptible optional properties sharing one builder channel.

use std::rc::Rc;

use flui_animation::{
    AnimatedValue, AnimatedValueView, AnimationError, AnimationRegistry, AnimationRegistryUpdate,
    MotionSpec, MotionUpdate, MotionValue,
};
use flui_foundation::{ChangeNotifier, Listenable, Subscription};

/// An owner named `label` in animation diagnostics whose changes notify
/// `notifications`.
pub(super) fn observed_property<T: MotionValue + 'static>(
    label: &'static str,
    initial: T,
    motion: MotionSpec,
    notifications: &Rc<ChangeNotifier>,
    animation_registry: Option<&AnimationRegistry>,
) -> Result<(AnimatedValue<T>, flui_foundation::Subscription), AnimationError> {
    let owner = AnimatedValue::builder(initial, motion)
        .debug_label(label)
        .build_on(animation_registry)?;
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

/// A staged relay change that commits only when its enclosing [`MotionUpdate`]
/// commits, leaving the existing relay untouched if admission fails.
#[must_use = "relay changes must commit when the motion update succeeds"]
pub(super) struct StagedRelay<'owners> {
    slot: &'owners mut Option<Subscription>,
    next: Option<Subscription>,
}

impl StagedRelay<'_> {
    pub(super) fn commit(self) {
        let outgoing = std::mem::replace(self.slot, self.next);
        drop(outgoing);
    }
}

impl<T: MotionValue + 'static> PropertyMotion<T> {
    pub(super) fn try_new(
        label: &'static str,
        initial: Option<T>,
        motion: MotionSpec,
        notifications: &Rc<ChangeNotifier>,
        animation_registry: Option<&AnimationRegistry>,
    ) -> Result<Self, AnimationError> {
        let (owner, relay) = initial
            .map(|initial| {
                observed_property(label, initial, motion, notifications, animation_registry)
            })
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
        update: &mut AnimationRegistryUpdate<'owners>,
        animation_registry: Option<&AnimationRegistry>,
    ) {
        if let Some(owner) = &mut self.owner {
            update.rebind(owner, animation_registry);
        }
    }

    pub(super) fn stage<'owners>(
        &'owners mut self,
        update: &mut MotionUpdate<'owners>,
        target: Option<T>,
        motion: MotionSpec,
        notifications: &Rc<ChangeNotifier>,
        animation_registry: Option<&AnimationRegistry>,
    ) -> Result<Option<StagedRelay<'owners>>, AnimationError> {
        let label = self.label;
        let staged = match (&mut self.owner, target) {
            (Some(owner), Some(target)) => {
                update.retarget(owner, target, motion)?;
                None
            }
            (owner @ None, Some(target)) => {
                // Appearing properties have no previous value to interpolate.
                let mut next = Self::try_new(
                    label,
                    Some(target),
                    motion,
                    notifications,
                    animation_registry,
                )?;
                update.replace(owner, next.owner);
                Some(StagedRelay {
                    slot: &mut self.relay,
                    next: next.relay.take(),
                })
            }
            (owner, None) => {
                if owner.is_some() {
                    update.replace(owner, None);
                    Some(StagedRelay {
                        slot: &mut self.relay,
                        next: None,
                    })
                } else {
                    None
                }
            }
        };
        Ok(staged)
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use super::*;

    #[test]
    fn failed_motion_update_preserves_existing_relay() {
        let notifications = Rc::new(ChangeNotifier::new());
        let hits = Rc::new(Cell::new(0usize));
        let _sub = notifications.listen({
            let hits = Rc::clone(&hits);
            Rc::new(move || hits.set(hits.get() + 1))
        });

        let motion = MotionSpec::default().duration(Duration::from_millis(100));
        let mut prop =
            PropertyMotion::try_new("test", Some(1.0_f64), motion.clone(), &notifications, None)
                .expect("valid initial property");

        let mut other =
            PropertyMotion::try_new("other", Some(0.0_f64), motion.clone(), &notifications, None)
                .expect("valid second property");

        // Stage removal of `prop`, then fail the MotionUpdate on `other` with NaN.
        let staged = Cell::new(None);
        let result = MotionUpdate::run_with(
            |update| {
                staged.set(prop.stage(update, None, motion.clone(), &notifications, None)?);
                let _ =
                    other.stage(update, Some(f64::NAN), motion.clone(), &notifications, None)?;
                Ok(())
            },
            || {
                if let Some(relay) = staged.take() {
                    relay.commit();
                }
            },
        );
        assert!(result.is_err(), "update was refused");

        // The existing owner was NOT removed; its relay must still forward notifications.
        let commit_relay = Cell::new(None);
        MotionUpdate::run_with(
            |update| {
                commit_relay.set(prop.stage(
                    update,
                    Some(2.0_f64),
                    MotionSpec::default().duration(Duration::ZERO),
                    &notifications,
                    None,
                )?);
                Ok(())
            },
            || {
                if let Some(relay) = commit_relay.take() {
                    relay.commit();
                }
            },
        )
        .expect("subsequent snap succeeds");
        assert!(
            hits.get() > 0,
            "existing relay must remain connected after a rolled-back MotionUpdate"
        );
    }
}
