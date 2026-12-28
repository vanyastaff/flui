//! Reporting a presentation's system-Back readiness, route location and flat
//! stack to its window (ADR-0255, ADR-0330 §5, ADR-0546).
//!
//! After each frame build and after each navigation edit or system-Back turn,
//! the presentation inspects its [`UrlOwnerSlot`] and sends a
//! [`SystemNavigationState`] to [`PlatformWindow::system_navigation`] only when
//! `handles_back`, `location` or `stack` changed since the last delivery.

use std::cell::RefCell;

use flui_foundation::panic::catch;
use flui_platform::{PlatformWindow, SystemNavigationState};
use flui_view::__runtime::UrlOwnerSlot;

/// Coalesces system-navigation state updates for one presentation's window.
#[derive(Debug, Default)]
pub(crate) struct SystemNavigationCoalescer {
    delivered: RefCell<Option<SystemNavigationState>>,
}

impl SystemNavigationCoalescer {
    /// Sync `url_owner`'s current `handles_back` and `location` to `window`
    /// when `window` exposes a system-navigation facet and either field changed.
    pub(crate) fn sync(&self, window: &dyn PlatformWindow, url_owner: &UrlOwnerSlot) {
        let Some(system_nav) = window.system_navigation() else {
            return;
        };
        let handles_back = url_owner.handles_back();
        let location = url_owner.location();
        let location_str = location
            .as_ref()
            .map(flui_view::navigation::RoutePath::as_str);
        let stack: Vec<String> = url_owner
            .stack()
            .into_iter()
            .map(|path| path.to_string())
            .collect();
        if let Some(last) = self.delivered.borrow().as_ref()
            && last.handles_back == handles_back
            && last.location.as_deref() == location_str
            && last.stack == stack
        {
            return;
        }
        let next =
            SystemNavigationState::with_stack(handles_back, location_str.map(str::to_owned), stack);
        let previous = self.delivered.replace(Some(next.clone()));
        if let Err(payload) = catch(|| {
            system_nav.set_state(&next);
        }) {
            if self.delivered.borrow().as_ref() == Some(&next) {
                self.delivered.replace(previous);
            }
            payload.raise();
        }
    }

    /// Forget the last delivery so the next frame or edit resends the current
    /// state after a detached surface reattaches.
    pub(crate) fn forget_delivery(&self) {
        *self.delivered.borrow_mut() = None;
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use flui_platform::SystemNavigationState;
    use flui_testing::host::HeadlessWindow;
    use flui_view::__runtime::{BackParticipant, UrlOwnerSlot};
    use flui_view::navigation::{NavigationIntent, NavigationRefused, RoutePath, UrlOwner};

    use super::SystemNavigationCoalescer;

    struct ScriptedNavigationOwner {
        handles_back: Cell<bool>,
        location: RefCell<Option<RoutePath>>,
        stack: RefCell<Vec<RoutePath>>,
    }

    impl ScriptedNavigationOwner {
        fn new(handles_back: bool, location: Option<&str>, stack: &[&str]) -> Rc<Self> {
            Rc::new(Self {
                handles_back: Cell::new(handles_back),
                location: RefCell::new(location.map(|s| RoutePath::parse(s).expect("valid path"))),
                stack: RefCell::new(
                    stack
                        .iter()
                        .map(|s| RoutePath::parse(s).expect("valid path"))
                        .collect(),
                ),
            })
        }

        fn set_stack(&self, stack: &[&str]) {
            *self.stack.borrow_mut() = stack
                .iter()
                .map(|s| RoutePath::parse(s).expect("valid path"))
                .collect();
        }
    }

    impl UrlOwner for ScriptedNavigationOwner {
        fn navigate(&self, _intent: NavigationIntent) -> Result<(), NavigationRefused> {
            Ok(())
        }

        fn location(&self) -> Option<RoutePath> {
            self.location.borrow().clone()
        }

        fn stack(&self) -> Vec<RoutePath> {
            self.stack.borrow().clone()
        }
    }

    impl BackParticipant for ScriptedNavigationOwner {
        fn handles_back(&self) -> bool {
            self.handles_back.get()
        }

        fn pop_back(&self) -> bool {
            false
        }
    }

    #[test]
    fn sync_delivers_when_only_stack_changes_and_coalesces_identical_triples() {
        let window = HeadlessWindow::new(400, 400);
        let slot = UrlOwnerSlot::new();
        let owner = ScriptedNavigationOwner::new(true, Some("/a"), &["/", "/a"]);
        let _url_reg = slot.register(&(Rc::clone(&owner) as Rc<dyn UrlOwner>));
        let _back_reg = slot.register_back_root(Rc::clone(&owner) as Rc<dyn BackParticipant>);

        let coalescer = SystemNavigationCoalescer::default();

        coalescer.sync(&window, &slot);
        assert_eq!(window.system_navigation_delivery_count(), 1);
        assert_eq!(
            window.system_navigation_state(),
            SystemNavigationState::with_stack(
                true,
                Some("/a".to_owned()),
                vec!["/".to_owned(), "/a".to_owned()],
            )
        );

        // Identical `(handles_back, location, stack)` is coalesced.
        coalescer.sync(&window, &slot);
        assert_eq!(
            window.system_navigation_delivery_count(),
            1,
            "unchanged triple must not resend"
        );

        // Mutating only `stack` while `handles_back` (true) and `location` ("/a")
        // stay constant and without calling `forget_delivery()` must deliver.
        owner.set_stack(&["/", "/x", "/a"]);
        coalescer.sync(&window, &slot);
        assert_eq!(
            window.system_navigation_delivery_count(),
            2,
            "an intermediate stack edit with equal handles_back and location must deliver"
        );
        assert_eq!(
            window.system_navigation_state().stack,
            vec!["/".to_owned(), "/x".to_owned(), "/a".to_owned()]
        );

        // Pushing a duplicate top route keeps `handles_back` and `location` equal
        // while changing `stack`: must deliver again.
        owner.set_stack(&["/", "/x", "/a", "/a"]);
        coalescer.sync(&window, &slot);
        assert_eq!(
            window.system_navigation_delivery_count(),
            3,
            "duplicate top route changing stack length must deliver"
        );
        assert_eq!(
            window.system_navigation_state().stack,
            vec![
                "/".to_owned(),
                "/x".to_owned(),
                "/a".to_owned(),
                "/a".to_owned(),
            ]
        );

        // `forget_delivery` forces a resend even when the triple is unchanged.
        coalescer.forget_delivery();
        coalescer.sync(&window, &slot);
        assert_eq!(window.system_navigation_delivery_count(), 4);
    }
}
