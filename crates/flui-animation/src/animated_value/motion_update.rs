//! Coordinated admission of independently owned property motion.

use super::{Admission, AnimatedValue, Change, PreparedRetarget, Terminal};
use crate::turn::Turn;
use crate::{AnimationError, MotionSpec, MotionValue};
use flui_foundation::panic::{PanicRecovery, RecoveryScope};
use std::rc::Rc;

trait Plan {
    fn validate(&self) -> Result<(), AnimationError>;
    fn install(&mut self, recovery: &mut RecoveryScope<'_>);
    fn publish(&mut self, recovery: &mut RecoveryScope<'_>);
    fn retire(&mut self, recovery: &mut RecoveryScope<'_>);
}

struct Retarget<'a, T: MotionValue + 'static> {
    owner: &'a mut AnimatedValue<T>,
    target: Terminal<Rc<T>>,
    motion: Terminal<MotionSpec>,
    prepared_retarget: Option<Terminal<PreparedRetarget<T>>>,
    admission: Option<Terminal<Admission<T>>>,
}

impl<T: MotionValue + 'static> Plan for Retarget<'_, T> {
    fn validate(&self) -> Result<(), AnimationError> {
        let prepared_retarget = self
            .prepared_retarget
            .as_ref()
            .expect("BUG: a staged update owns prepared motion");
        self.owner
            .driven
            .controller()
            .validate_value_seam(&prepared_retarget.seam)
    }

    fn install(&mut self, recovery: &mut RecoveryScope<'_>) {
        let prepared_retarget = self
            .prepared_retarget
            .take()
            .expect("BUG: a validated update owns prepared motion");
        // Every seam was validated with no intervening callouts. Exclusive
        // owner borrows prevent a participant from appearing twice.
        let admission = self
            .owner
            .install(
                prepared_retarget.into_inner(),
                &mut self.target,
                &mut self.motion,
                recovery,
            )
            .expect("BUG: validated grouped motion admits without intervening user code");
        self.admission = Some(Terminal::new(admission));
    }

    fn publish(&mut self, recovery: &mut RecoveryScope<'_>) {
        let admission = self
            .admission
            .take()
            .expect("BUG: admitted motion owns publication");
        let future = admission.into_inner().publish(recovery);
        recovery.retire(future);
    }

    fn retire(&mut self, recovery: &mut RecoveryScope<'_>) {
        if self.admission.is_some() {
            self.publish(recovery);
        }
    }
}

/// Where a staged run starts.
enum Start<T: MotionValue> {
    /// At what is published, or where the change says.
    Seam(Change<T::Vector>),
    /// At this value, at rest.
    Rest(T),
}

struct Replace<'a, T: MotionValue + 'static> {
    owner: &'a mut Option<AnimatedValue<T>>,
    next: Option<Terminal<AnimatedValue<T>>>,
    outgoing: Option<Terminal<AnimatedValue<T>>>,
    disposal: Option<Terminal<crate::driven::DrivenRetirement>>,
}

struct Dispose<'a, T: MotionValue + 'static> {
    owner: &'a mut AnimatedValue<T>,
    disposal: Option<Terminal<crate::driven::DrivenRetirement>>,
}

impl<T: MotionValue + 'static> Plan for Dispose<'_, T> {
    fn validate(&self) -> Result<(), AnimationError> {
        Ok(())
    }
    fn install(&mut self, _recovery: &mut RecoveryScope<'_>) {
        self.disposal = Some(Terminal::new(self.owner.driven.get_mut().prepare_dispose()));
    }
    fn publish(&mut self, recovery: &mut RecoveryScope<'_>) {
        self.disposal
            .take()
            .expect("BUG: a closed owner has retirement custody")
            .into_inner()
            .publish(recovery);
    }
    fn retire(&mut self, recovery: &mut RecoveryScope<'_>) {
        if self.disposal.is_some() {
            self.publish(recovery);
        }
    }
}

impl<T: MotionValue + 'static> Plan for Replace<'_, T> {
    fn validate(&self) -> Result<(), AnimationError> {
        Ok(())
    }
    fn install(&mut self, _recovery: &mut RecoveryScope<'_>) {
        self.outgoing = std::mem::replace(self.owner, self.next.take().map(Terminal::into_inner))
            .map(Terminal::new);
        if let Some(outgoing) = &mut self.outgoing {
            self.disposal = Some(Terminal::new(
                outgoing.get_mut().driven.get_mut().prepare_dispose(),
            ));
        }
    }
    fn publish(&mut self, recovery: &mut RecoveryScope<'_>) {
        if let Some(disposal) = self.disposal.take() {
            disposal.into_inner().publish(recovery);
        }
        recovery.retire(self.outgoing.take());
    }
    fn retire(&mut self, recovery: &mut RecoveryScope<'_>) {
        if self.disposal.is_some() {
            self.publish(recovery);
        }
        for owner in [&mut self.next, &mut self.outgoing].into_iter().flatten() {
            recovery.run_with(|scope| owner.get_mut().dispose_with_recovery(scope));
        }
    }
}

/// Prepares several independent values before changing any of their runs.
///
/// Use [`Self::run`] to delimit the update. Converters and curves run during
/// preparation; every sampled identity is checked again before installation.
/// Only after all owners are installed can listeners, wakers and outgoing
/// captures run. A refused or interrupted preparation admits no prefix.
pub struct MotionUpdate<'owners> {
    plans: Vec<Terminal<Box<dyn Plan + 'owners>>>,
    refusal: Option<AnimationError>,
}

impl std::fmt::Debug for MotionUpdate<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MotionUpdate")
            .field("refusal", &self.refusal)
            .finish_non_exhaustive()
    }
}

impl<'owners> MotionUpdate<'owners> {
    /// Prepare and apply a coordinated update, then publish its deliveries.
    ///
    /// # Errors
    /// Returns the first preparation refusal, or `ReentrantMotion` when a
    /// later callout invalidates an earlier participant's published seam.
    pub fn run(
        action: impl FnOnce(&mut MotionUpdate<'owners>) -> Result<(), AnimationError>,
    ) -> Result<(), AnimationError> {
        Self::run_with(action, || {})
    }

    /// Run an update with a callback after all owner changes are admitted and
    /// before their deliveries. A consumer can publish associated geometry
    /// here. The callback runs outside borrows; a panic still drains admitted
    /// delivery and propagates after cleanup.
    ///
    /// # Errors
    /// Refused preparation leaves both the owners and callback untouched.
    pub fn run_with(
        action: impl FnOnce(&mut MotionUpdate<'owners>) -> Result<(), AnimationError>,
        admitted: impl FnOnce(),
    ) -> Result<(), AnimationError> {
        let mut recovery = PanicRecovery::new();
        let mut result = Err(AnimationError::AdmissionAborted);
        let mut update = MotionUpdate {
            plans: Vec::new(),
            refusal: None,
        };
        recovery.run_with(|scope| {
            result = action(&mut update);
            if result.is_ok() {
                result = update.commit(scope, admitted);
            }
        });
        for mut plan in update.plans {
            recovery.run_with(|scope| plan.get_mut().retire(scope));
            recovery.retire(plan);
        }
        recovery.finish();
        crate::refusal::report("MotionUpdate::run", || None, result)
    }

    /// Stage a replacement preserving the last published value and velocity.
    ///
    /// # Errors
    /// Refuses invalid motion; the whole update remains refused even if the
    /// calling closure ignores this error.
    pub fn retarget<T: MotionValue + 'static>(
        &mut self,
        owner: &'owners mut AnimatedValue<T>,
        target: T,
        motion: MotionSpec,
    ) -> Result<(), AnimationError> {
        self.stage(owner, target, motion, Start::Seam(Change::Animate))
    }

    /// Stage an exact value taken at once, ending the run, as [`AnimatedValue::snap_to`] does.
    ///
    /// # Errors
    /// Refuses non-finite components.
    pub fn snap_to<T: MotionValue + 'static>(
        &mut self,
        owner: &'owners mut AnimatedValue<T>,
        value: T,
    ) -> Result<(), AnimationError> {
        let motion = owner.motion.get().clone();
        self.stage(owner, value, motion, Start::Seam(Change::Snap))
    }

    /// See [`stage_turn`](crate::__runtime::stage_turn).
    pub(crate) fn take_turn<T: MotionValue + 'static>(
        &mut self,
        owner: &'owners mut AnimatedValue<T>,
        turn: Turn<T::Vector>,
        target: T,
        motion: MotionSpec,
    ) -> Result<(), AnimationError> {
        self.stage(owner, target, motion, Start::Seam(Change::Continue(turn)))
    }

    /// Stage a replacement from an explicit resting origin. This is for
    /// scalar progress whose consumer reanchors a non-vector representation.
    /// The origin and new run are committed in one admission.
    ///
    /// # Errors
    /// Refuses a non-finite origin, target or unrepresentable motion.
    pub fn restart<T: MotionValue + 'static>(
        &mut self,
        owner: &'owners mut AnimatedValue<T>,
        origin: T,
        target: T,
        motion: MotionSpec,
    ) -> Result<(), AnimationError> {
        self.stage(owner, target, motion, Start::Rest(origin))
    }

    /// Stage appearance or disappearance of an optional property owner.
    /// An outgoing owner retires only after every participant is installed.
    pub fn replace<T: MotionValue + 'static>(
        &mut self,
        owner: &'owners mut Option<AnimatedValue<T>>,
        next: Option<AnimatedValue<T>>,
    ) {
        self.plans.push(Terminal::new(Box::new(Replace {
            owner,
            next: next.map(Terminal::new),
            outgoing: None,
            disposal: None,
        })));
    }

    /// Stage logical closure of a required owner. Its last published value
    /// stays readable; cancellation runs after every group member is closed.
    pub fn dispose<T: MotionValue + 'static>(&mut self, owner: &'owners mut AnimatedValue<T>) {
        self.plans.push(Terminal::new(Box::new(Dispose {
            owner,
            disposal: None,
        })));
    }

    fn stage<T: MotionValue + 'static>(
        &mut self,
        owner: &'owners mut AnimatedValue<T>,
        target: T,
        motion: MotionSpec,
        start: Start<T>,
    ) -> Result<(), AnimationError> {
        let target = Terminal::new(Rc::new(target));
        let motion = Terminal::new(motion);
        let (seam, origin) = match start {
            Start::Seam(change) => (change, None),
            Start::Rest(origin) => (Change::Animate, Some(Rc::new(origin))),
        };
        let origin = Terminal::new(origin);
        if let Some(error) = &self.refusal {
            return Err(error.clone());
        }
        self.refusal = Some(AnimationError::AdmissionAborted);
        // The conversion is user code: a caught panic of it leaves the update refused.
        let change = origin.get().as_ref().map_or(seam, |origin| {
            Change::Continue(Turn::resting(origin.to_vector()))
        });
        let prepared_retarget = match owner.prepare(&target, &motion, change, origin.get().as_ref())
        {
            Ok(prepared_retarget) => prepared_retarget,
            Err(error) => {
                self.refusal = Some(error.clone());
                return Err(error);
            }
        };
        self.plans.push(Terminal::new(Box::new(Retarget {
            owner,
            target,
            motion,
            prepared_retarget: Some(Terminal::new(prepared_retarget)),
            admission: None,
        })));
        self.refusal = None;
        Ok(())
    }

    fn commit(
        &mut self,
        recovery: &mut RecoveryScope<'_>,
        admitted: impl FnOnce(),
    ) -> Result<(), AnimationError> {
        if let Some(error) = &self.refusal {
            return Err(error.clone());
        }
        for plan in &self.plans {
            plan.validate()?;
        }
        for plan in &mut self.plans {
            plan.get_mut().install(recovery);
        }
        recovery.run(admitted);
        for plan in &mut self.plans {
            recovery.run_with(|scope| plan.get_mut().publish(scope));
        }
        Ok(())
    }
}
