//! Android API 33+ `OnBackInvokedCallback` registration state model
//! (ADR-0255 decision 3, ADR-0377).
//!
//! Android 13 and later route system Back through the Activity's
//! `OnBackInvokedDispatcher` instead of `KEYCODE_BACK` when the manifest sets
//! `android:enableOnBackInvokedCallback="true"`. To preserve Android's native
//! predictive back-to-home animation at the root route, the window registers an
//! `OnBackInvokedCallback` proxy (at `PRIORITY_DEFAULT`, `0`) only while the
//! presentation's active route tree reports `handles_back == true`, and
//! unregisters it as soon as `handles_back` becomes `false`, the Activity's
//! window detaches, or the window retires.

#![forbid(unsafe_code)]

/// What one state check asks of `OnBackInvokedDispatcher` on the Java main
/// thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackRegistrationStep {
    /// Register the window's callback proxy at `PRIORITY_DEFAULT` (`0`).
    Register,
    /// Unregister the window's callback proxy.
    Unregister,
    /// Keep the dispatcher's registration as it stands.
    NoChange,
}

/// Tracks whether a window wants to intercept system Back, whether its Activity
/// window is attached, whether it has retired, and whether its callback is
/// currently registered with `OnBackInvokedDispatcher`.
///
/// [`Self::plan`] inspects what JNI action is owed without mutating
/// `registered`; [`Self::commit`] records the outcome only after the JNI call
/// succeeds, so a failed registration or unregistration never leaves the state
/// wedged out of sync with Android.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BackInvokedRegistration {
    wanted: bool,
    attached: bool,
    retired: bool,
    registered: bool,
}

impl BackInvokedRegistration {
    #[must_use]
    pub(crate) const fn new(attached: bool) -> Self {
        Self {
            wanted: false,
            attached,
            retired: false,
            registered: false,
        }
    }

    /// Update whether the presentation's route tree handles system Back.
    pub(crate) fn set_wanted(&mut self, handles_back: bool) {
        if !self.retired {
            self.wanted = handles_back;
        }
    }

    /// Update whether the Activity currently has an attached window.
    pub(crate) fn set_activity_attached(&mut self, attached: bool) {
        if !self.retired {
            self.attached = attached;
        }
    }

    /// Permanently retire this registration when the window closes.
    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.wanted = false;
        self.attached = false;
    }

    /// Whether the window has permanently retired.
    #[must_use]
    pub(crate) const fn is_retired(&self) -> bool {
        self.retired
    }

    /// Whether the callback is currently registered with Android.
    #[must_use]
    pub(crate) const fn is_registered(&self) -> bool {
        self.registered
    }

    /// Compute the next JNI step owed to reconcile `registered` with
    /// `(wanted, attached, retired)` without advancing `registered` yet.
    #[must_use]
    pub(crate) const fn plan(&self) -> BackRegistrationStep {
        let should_register = !self.retired && self.wanted && self.attached;
        match (self.registered, should_register) {
            (false, true) => BackRegistrationStep::Register,
            (true, false) => BackRegistrationStep::Unregister,
            (true, true) | (false, false) => BackRegistrationStep::NoChange,
        }
    }

    /// Record that `step` completed on `OnBackInvokedDispatcher`.
    pub(crate) fn commit(&mut self, step: BackRegistrationStep) {
        match step {
            BackRegistrationStep::Register => self.registered = true,
            BackRegistrationStep::Unregister => self.registered = false,
            BackRegistrationStep::NoChange => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{BackInvokedRegistration, BackRegistrationStep};

    fn reconcile_ok(reg: &mut BackInvokedRegistration) -> BackRegistrationStep {
        let step = reg.plan();
        reg.commit(step);
        step
    }

    #[test]
    fn back_invoked_registration_tracks_handles_back_and_activity_lifetime() {
        let mut reg = BackInvokedRegistration::new(true);
        assert!(!reg.is_registered());
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::NoChange);

        reg.set_wanted(true);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Register);
        assert!(reg.is_registered());
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::NoChange);

        // If registration failed before commit, `plan()` retries `Register`.
        let mut failed = BackInvokedRegistration::new(true);
        failed.set_wanted(true);
        assert_eq!(failed.plan(), BackRegistrationStep::Register);
        assert!(!failed.is_registered());
        assert_eq!(failed.plan(), BackRegistrationStep::Register);

        // Returning to root unregisters so Android runs predictive back-to-home.
        reg.set_wanted(false);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Unregister);
        assert!(!reg.is_registered());

        // Detaching the Activity window unregisters; reattaching re-registers.
        reg.set_wanted(true);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Register);
        reg.set_activity_attached(false);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Unregister);
        assert!(!reg.is_registered());
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::NoChange);

        reg.set_activity_attached(true);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Register);
        assert!(reg.is_registered());

        // Retirement unregisters and ignores subsequent `set_wanted` / `set_activity_attached`.
        reg.retire();
        assert!(reg.is_retired());
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::Unregister);
        assert!(!reg.is_registered());
        reg.set_wanted(true);
        reg.set_activity_attached(true);
        assert_eq!(reconcile_ok(&mut reg), BackRegistrationStep::NoChange);
    }
}
