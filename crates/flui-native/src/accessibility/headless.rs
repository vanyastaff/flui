//! The headless host's accessibility: a counter of what a window published.

use std::cell::RefCell;
use std::rc::Rc;

/// The headless host's [`PlatformAccessibility`](flui_semantics::platform::PlatformAccessibility),
/// backing its windows'
/// [`HostWindow::accessibility`](crate::HostWindow::accessibility).
///
/// Counts the trees published while an assistive technology is attached, so a
/// test can tell that publishing reached the platform only then. Activation is
/// drivable ([`set_active`](Self::set_active)) because the interesting
/// behaviour is conditional on it: a composition root must start assembly on
/// attach and stop on detach, and neither is observable without being able to
/// fake the signal. Its own methods name no AccessKit type (ADR-0151 §8): the
/// trees and action listeners it hears come through `PlatformAccessibility`,
/// `flui-semantics`' trait.
#[derive(Default)]
pub struct FakeAccessibility {
    state: RefCell<FakeAccessibilityState>,
}

#[derive(Default)]
struct FakeAccessibilityState {
    active: bool,
    published: usize,
    /// Every update sent, attached or not.
    sent: usize,
    /// Of `sent`, the self-contained trees.
    sent_whole: usize,
    activation_listener: Option<flui_semantics::platform::AccessibilityActivationListener>,
}

impl FakeAccessibility {
    /// Create a fresh recorder, inactive and with nothing published.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many trees were published while active.
    #[must_use]
    pub fn published_count(&self) -> usize {
        self.state.borrow().published
    }

    /// How many updates the window sent, attached or not: what a composition
    /// root built for assistive technology.
    #[must_use]
    pub fn sent_count(&self) -> usize {
        self.state.borrow().sent
    }

    /// How many of those were whole trees, which stand alone, rather than
    /// changes to the last one: what a fresh assistive technology is answered
    /// with.
    #[must_use]
    pub fn sent_whole_count(&self) -> usize {
        self.state.borrow().sent_whole
    }

    /// Simulate assistive technology attaching or detaching, notifying the
    /// registered listener.
    ///
    /// The listener is cloned out of the borrow before being called, so a
    /// listener that publishes (or otherwise re-enters this fake) does not
    /// panic against the borrow that dispatched it, following the same
    /// clone-and-release discipline the real platform paths use.
    pub fn set_active(&self, active: bool) {
        let listener = {
            let mut state = self.state.borrow_mut();
            // Attach/detach is a *transition*. Re-notifying on an unchanged
            // state would drive redundant enable/disable cycles in a
            // composition root that starts and stops assembly off this signal.
            if state.active == active {
                return;
            }
            state.active = active;
            state.activation_listener.clone()
        };
        if let Some(listener) = listener {
            listener(active);
        }
    }
}

impl std::fmt::Debug for FakeAccessibility {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = self.state.borrow();
        f.debug_struct("FakeAccessibility")
            .field("active", &state.active)
            .field("published_count", &state.published)
            .field("sent_count", &state.sent)
            .finish_non_exhaustive()
    }
}

impl flui_semantics::platform::PlatformAccessibility for FakeAccessibility {
    fn publish(&self, update: &accesskit::TreeUpdate) {
        let mut state = self.state.borrow_mut();
        state.sent = state.sent.saturating_add(1);
        if update.tree.is_some() {
            state.sent_whole = state.sent_whole.saturating_add(1);
        }
        // Inactive means nothing is listening: the update is dropped rather
        // than counted, mirroring the real adapter's `update_if_active`.
        if state.active {
            state.published = state.published.saturating_add(1);
        }
    }

    fn is_active(&self) -> bool {
        self.state.borrow().active
    }

    fn set_activation_listener(
        &self,
        listener: flui_semantics::platform::AccessibilityActivationListener,
    ) {
        let displaced = self
            .state
            .borrow_mut()
            .activation_listener
            .replace(listener);
        crate::owner::panic_boundary::contain_owner_callback(|| drop(displaced));
    }

    /// No assistive technology asks a headless window for an action, so the
    /// listener is dropped here, outside any lock.
    fn set_action_listener(&self, listener: flui_semantics::platform::AccessibilityActionListener) {
        crate::owner::panic_boundary::contain_owner_callback(|| drop(listener));
    }

    /// The native headless host plays no screen reader; `flui-testing`'s does.
    fn assistive_focus_support(&self) -> flui_semantics::platform::AssistiveFocusSupport {
        flui_semantics::platform::AssistiveFocusSupport::Unreported
    }
}

/// The recorder put nothing on its window and records no focus.
impl crate::host::WindowAccessibility for FakeAccessibility {
    fn detach(&self) {}

    fn focus_changed(&self, _: bool) {}

    /// The window keeps what it told
    /// ([`HeadlessWindowSystem::accessibility_bounds`](crate::testing::HeadlessWindowSystem::accessibility_bounds)),
    /// where a test reads it.
    fn bounds_changed(&self, _: crate::host::ScreenBounds) {}
}

/// Each headless window gets a recorder of its own.
impl crate::host::Accessibility<()> for FakeAccessibility {
    fn for_window((): &()) -> Rc<dyn crate::host::WindowAccessibility> {
        Rc::new(Self::new())
    }
}
