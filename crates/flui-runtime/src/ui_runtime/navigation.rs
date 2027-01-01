//! Navigation addressed to a presentation from outside its widgets (ADR-0330 §5).

use std::cell::Cell;

use flui_foundation::PresentationId;
use flui_view::navigation::{
    NavigationIntent, NavigationRefused, OpenDeclarations, OpenUrlRefused, OpenedUrl,
};

use super::UiRuntime;

impl UiRuntime {
    /// Apply `intent` to presentation `presentation`'s URL owner, the
    /// outermost `Router` of its tree, as Flutter's Router applies the route
    /// information the platform reports. This is where a location a
    /// development tool asks for enters the tree, and where
    /// [`open_url`](Self::open_url) hands an admitted URL's path. The owner
    /// runs inside this UI runtime's owner scope, and its edit is built on
    /// the next frame.
    ///
    /// # Errors
    ///
    /// [`NavigationRefused::NoPresentation`] when this UI runtime hosts no
    /// such presentation; [`NavigationRefused::NoUrlOwner`] when its tree has
    /// no `Router`; and whatever the Router refuses with
    /// ([`NavigationRefused::NoMatch`] for a path none of its routes match,
    /// [`NavigationRefused::Busy`] in the middle of another edit or a build).
    /// A refused intent leaves the stack unchanged.
    pub fn navigate(
        &self,
        presentation: PresentationId,
        intent: NavigationIntent,
    ) -> Result<(), NavigationRefused> {
        let state = self
            .presentations
            .get(presentation)
            .ok_or(NavigationRefused::NoPresentation)?;
        let slot = state.url_owner.clone();
        // The edit's own hooks (`PopScope`, observers, `Route::dispose`) are user
        // code: the platform hears the stack the edit left even when one of them
        // panics, and that first panic resumes afterwards.
        let mut failure = flui_foundation::panic::FirstPanic::new();
        let result = failure.contain(|| self.enter(|_| slot.navigate(intent)));
        failure.contain(|| {
            if let Some(state) = self.presentations.get(presentation) {
                state.sync_system_navigation();
            }
        });
        failure.resume();
        result.expect("BUG: the navigation ran when no panic resumed")
    }

    /// Deliver a system Back action from the platform shell (Android's
    /// `OnBackInvokedCallback` or the browser's `popstate` listener) to
    /// `presentation` (ADR-0255, ADR-0330 §5).
    ///
    /// Dispatches a `NamedKey::GoBack` press and release through the
    /// presentation's focus tree so focused nested routes, modal dialogs and
    /// custom `BackIntent` actions run first, falling back to the presentation's
    /// active route stacks (`NavigationOp::Pop`) when keyboard focus sits above
    /// every route scope. The press is the one a pointer's back button makes
    /// (`FocusManager::dispatch_pointer_back`): it neither shows keyboard focus
    /// nor ends a held keyboard key. The window's
    /// [`PlatformSystemNavigation`](flui_platform::PlatformSystemNavigation)
    /// state is sent again before returning, even when it did not change, so a
    /// shell that popped its own entry (the browser's sentinel) re-arms it after
    /// a `PopScope` refused the pop.
    pub fn handle_system_back(&self, presentation: PresentationId) -> bool {
        use flui_platform::input::keyboard::{KeyPress, KeyState};

        let Some(state) = self.presentations.get(presentation) else {
            return false;
        };
        if state.closing_requested.get()
            || self.host_lifecycle.get()
                == super::HostLifecycle::Observed(flui_scheduler::AppLifecycleState::Detached)
        {
            return false;
        }
        self.enter(|_| {
            let clock = state.clock();
            let now = clock.now();
            clock.stamp_input_epoch(now);
            let time = self.event_time_at(now);
            let handled = Cell::new(false);
            let dispatch = Self::dispatch_after_pending_motion(state, || {
                // Each step is user code; a panic in one still lets the next run.
                let mut steps = flui_foundation::panic::FirstPanic::new();
                steps.contain(|| {
                    handled.set(
                        state
                            .focus_manager()
                            .dispatch_pointer_back(KeyState::Down(KeyPress::First), time)
                            .is_handled(),
                    );
                });
                steps.contain(|| {
                    let _ = state
                        .focus_manager()
                        .dispatch_pointer_back(KeyState::Up, time);
                });
                if !handled.get() {
                    steps.contain(|| handled.set(state.url_owner.pop_back()));
                }
                steps.resume();
            });
            // Sent again whatever it was: the shell popped its own entry.
            state.system_navigation.forget_delivery();
            self.finish_addressed_input_dispatch(state, dispatch);
            handled.get()
        })
    }

    /// Deliver a platform-initiated history location traversal (for example,
    /// browser Forward or a jump in the browser's history dropdown, ADR-0546)
    /// to `presentation`.
    ///
    /// Parses `location` as a [`RoutePath`](flui_view::navigation::RoutePath)
    /// and applies [`NavigationOp::Go`](flui_view::navigation::NavigationOp::Go),
    /// notifying `RouterHandle` listeners on commit and forcing a fresh
    /// [`SystemNavigationState`](flui_platform::SystemNavigationState) delivery
    /// even when the guard refuses or the path does not match, so the browser
    /// adapter can reconcile its history cursor back to the committed entry.
    ///
    /// # Errors
    ///
    /// [`NavigationRefused::NoPresentation`] when this UI runtime hosts no
    /// such presentation or it is closing/detached, [`NavigationRefused::NoMatch`]
    /// when `location` exceeds [`OpenedUrl::MAX_LEN`] or does not parse/match,
    /// and whatever the URL owner refuses with.
    pub fn handle_system_location(
        &self,
        presentation: PresentationId,
        location: &str,
    ) -> Result<(), NavigationRefused> {
        let state = self
            .presentations
            .get(presentation)
            .ok_or(NavigationRefused::NoPresentation)?;
        if state.closing_requested.get()
            || self.host_lifecycle.get()
                == super::HostLifecycle::Observed(flui_scheduler::AppLifecycleState::Detached)
        {
            return Err(NavigationRefused::NoPresentation);
        }
        let slot = state.url_owner.clone();
        let mut failure = flui_foundation::panic::FirstPanic::new();
        let result = if location.len() > flui_view::navigation::OpenedUrl::MAX_LEN {
            Err(NavigationRefused::NoMatch(
                flui_view::navigation::RoutePath::root(),
            ))
        } else {
            match flui_view::navigation::RoutePath::parse(location) {
                Ok(path) => failure
                    .contain(|| {
                        self.enter(|_| {
                            slot.navigate(NavigationIntent::new(
                                flui_view::navigation::NavigationOp::Go(path),
                            ))
                        })
                    })
                    .unwrap_or(Err(NavigationRefused::NoUrlOwner)),
                Err(_) => Err(NavigationRefused::NoMatch(
                    flui_view::navigation::RoutePath::root(),
                )),
            }
        };
        failure.contain(|| {
            if let Some(state) = self.presentations.get(presentation) {
                state.system_navigation.forget_delivery();
                state.sync_system_navigation();
            }
        });
        failure.resume();
        result
    }

    /// Deliver a live predictive-back gesture update (Android 14+
    /// `OnBackAnimationCallback`, ADR-0547) to `presentation`.
    ///
    /// On `Started`, `Progressed`, and `Cancelled`, drives the innermost
    /// poppable `TransitionRoute`'s animation controller directly. On
    /// `Committed`, finishes the active predictive gesture or falls back to
    /// [`handle_system_back`](Self::handle_system_back) when no gesture was
    /// started (for example, a route guarded by `PopScope(can_pop: false)`).
    pub fn handle_back_gesture(
        &self,
        presentation: PresentationId,
        event: flui_platform::BackGestureEvent,
    ) -> bool {
        use flui_platform::BackGestureEvent;
        use flui_view::__runtime::PredictiveBackEvent;

        let Some(state) = self.presentations.get(presentation) else {
            return false;
        };
        if state.closing_requested.get()
            || matches!(
                self.host_lifecycle.get(),
                super::HostLifecycle::Stopping
                    | super::HostLifecycle::Observed(flui_scheduler::AppLifecycleState::Detached)
            )
            || state.window_execution.get() == flui_platform::WindowExecutionState::Detached
        {
            if let Some((_, root_id)) = state.predictive_back_active.replace(None) {
                let slot = state.url_owner.clone();
                let mut failure = flui_foundation::panic::FirstPanic::new();
                failure.contain(|| {
                    self.enter(|_| {
                        slot.predictive_back_for(root_id, PredictiveBackEvent::Cancelled)
                    })
                });
                failure.resume();
            }
            return false;
        }
        let slot = state.url_owner.clone();
        // Enforce balanced `Started -> Progressed* -> Committed | Cancelled`
        // bound to the exact `BackRoot` registration that admitted `Started`
        // at the runtime seam so every host (native and headless) follows the
        // same gesture contract (ADR-0547).
        let (root_id, view_event) = match event {
            BackGestureEvent::Started { edge, .. } => {
                if state.predictive_back_active.get().is_some() {
                    return false;
                }
                let Some(root_id) = slot.active_back_root_id() else {
                    return false;
                };
                state.predictive_back_active.set(Some((edge, root_id)));
                (root_id, PredictiveBackEvent::Started)
            }
            BackGestureEvent::Progressed { progress, .. } => {
                let Some((_, root_id)) = state.predictive_back_active.get() else {
                    return false;
                };
                if !progress.is_finite() {
                    return false;
                }
                (
                    root_id,
                    PredictiveBackEvent::Progressed(progress.clamp(0.0, 1.0)),
                )
            }
            BackGestureEvent::Committed => {
                let Some((_, root_id)) = state.predictive_back_active.replace(None) else {
                    return self.handle_system_back(presentation);
                };
                (root_id, PredictiveBackEvent::Committed)
            }
            BackGestureEvent::Cancelled => {
                let Some((_, root_id)) = state.predictive_back_active.replace(None) else {
                    return false;
                };
                (root_id, PredictiveBackEvent::Cancelled)
            }
            _ => return false,
        };
        let mut failure = flui_foundation::panic::FirstPanic::new();
        let outcome = failure
            .contain(|| self.enter(|_| slot.predictive_back_for(root_id, view_event)))
            .flatten();
        let consumed = outcome.unwrap_or(false);
        if matches!(event, BackGestureEvent::Started { .. }) && !consumed {
            // If no scrubbable route started a gesture (e.g. a PopScope or
            // NavigationBlocker route), leave the state clean so a later
            // `Committed` falls back to `handle_system_back`.
            if let Some(state) = self.presentations.get(presentation) {
                state.predictive_back_active.set(None);
            }
        }
        if matches!(
            event,
            BackGestureEvent::Committed | BackGestureEvent::Cancelled
        ) {
            failure.contain(|| {
                if let Some(state) = self.presentations.get(presentation) {
                    state.system_navigation.forget_delivery();
                    state.sync_system_navigation();
                }
            });
        }
        failure.resume();
        consumed
    }

    /// Open `url`, a URL the platform opened for presentation
    /// `presentation`, as Flutter's engine hands a deep link to its Router:
    /// the URL is split ([`OpenedUrl::parse`]), admitted by the application's
    /// [`OpenDeclarations`], and its path is applied as a
    /// [`NavigationOp::Go`](flui_view::navigation::NavigationOp::Go), so the
    /// pages it shares with the current stack stay. A URL that arrives before
    /// the presentation's first frame, when no `Router` has mounted yet,
    /// becomes the location the first Router
    /// opens on (a cold start). Every host and the headless one open URLs
    /// through here, so the length bound, the declaration check and the cold
    /// start hold on every platform.
    ///
    /// # Errors
    ///
    /// The [`OpenUrlRefused`] of a URL that is too long, malformed or not
    /// declared, and [`OpenUrlRefused::Navigation`] with what
    /// [`navigate`](Self::navigate) refuses (`NoUrlOwner` only after the
    /// first frame). A refused URL leaves the stack unchanged.
    pub fn open_url(&self, presentation: PresentationId, url: &str) -> Result<(), OpenUrlRefused> {
        let url = OpenedUrl::parse(url)?;
        self.open_declarations
            .get()
            .admit(&url, self.page_origin.borrow().as_ref())?;
        let slot = self
            .presentations
            .get(presentation)
            .map(|state| state.url_owner.clone())
            .ok_or(NavigationRefused::NoPresentation)?;
        let path = url.path().clone();
        let mut failure = flui_foundation::panic::FirstPanic::new();
        let opened = failure.contain(|| self.enter(|_| slot.open_at(path)));
        failure.contain(|| {
            if let Some(state) = self.presentations.get(presentation) {
                state.sync_system_navigation();
            }
        });
        failure.resume();
        opened.expect("BUG: the open ran when no panic resumed")?;
        Ok(())
    }

    /// Set the URLs the application declares it opens, which
    /// [`open_url`](Self::open_url) admits from then on. The runner sets
    /// them from the application's `[package.metadata.flui.declares]`
    /// before the platform delivers the first URL.
    pub fn set_open_declarations(&self, declarations: OpenDeclarations) {
        self.open_declarations.set(declarations);
    }

    /// Admit, from then on, the URLs of `origin`, the page the application
    /// runs in on the web (`location.origin`: scheme, host and port), beside
    /// the declarations: a web application's own address opens it without
    /// naming its domain among the associated ones. Only that origin is
    /// admitted, compared whole ([`OpenedUrl::same_origin`]): another
    /// scheme, port or subdomain is still admitted by the declarations
    /// alone. The runner sets it from the web platform before the platform
    /// delivers the page's address.
    ///
    /// # Errors
    ///
    /// What [`OpenedUrl::parse`] refuses `origin` with; nothing is admitted
    /// then.
    pub fn set_page_origin(&self, origin: &str) -> Result<(), OpenUrlRefused> {
        let origin = OpenedUrl::parse(origin)?;
        if origin.host().is_none() {
            return Err(OpenUrlRefused::UndeclaredDomain { host: None });
        }
        *self.page_origin.borrow_mut() = Some(origin);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use flui_platform::{BackGestureEdge, BackGestureEvent, WindowExecutionState};
    use flui_view::__runtime::{BackParticipant, PredictiveBackEvent};

    use super::UiRuntime;

    struct MockBackRoot {
        accept_start: bool,
        pop_calls: Cell<u32>,
        events: RefCell<Vec<PredictiveBackEvent>>,
    }

    impl MockBackRoot {
        fn new(accept_start: bool) -> Rc<Self> {
            Rc::new(Self {
                accept_start,
                pop_calls: Cell::new(0),
                events: RefCell::new(Vec::new()),
            })
        }
    }

    impl BackParticipant for MockBackRoot {
        fn handles_back(&self) -> bool {
            true
        }

        fn pop_back(&self) -> bool {
            self.pop_calls.set(self.pop_calls.get() + 1);
            true
        }

        fn predictive_back(&self, event: PredictiveBackEvent) -> bool {
            self.events.borrow_mut().push(event);
            if event == PredictiveBackEvent::Started {
                self.accept_start
            } else {
                true
            }
        }
    }

    #[test]
    fn handle_back_gesture_binds_to_admitting_back_root_and_cancels_on_window_detach() {
        let ui_runtime = UiRuntime::for_test();
        let presentation = ui_runtime.presentation_id();
        let slot = ui_runtime
            .presentations
            .get(presentation)
            .expect("primary presentation")
            .url_owner
            .clone();

        let root_a = MockBackRoot::new(true);
        let reg_a = slot.register_back_root(root_a.clone() as Rc<dyn BackParticipant>);

        assert!(ui_runtime.handle_back_gesture(
            presentation,
            BackGestureEvent::Started {
                edge: BackGestureEdge::Left,
                touch_x: 2.0,
                touch_y: 80.0,
            },
        ));
        // Duplicate Started while active and non-finite progress are rejected at the seam.
        assert!(!ui_runtime.handle_back_gesture(
            presentation,
            BackGestureEvent::Started {
                edge: BackGestureEdge::Right,
                touch_x: 398.0,
                touch_y: 80.0,
            },
        ));
        assert!(!ui_runtime.handle_back_gesture(
            presentation,
            BackGestureEvent::Progressed {
                edge: BackGestureEdge::Left,
                progress: f32::NAN,
                touch_x: 40.0,
                touch_y: 80.0,
            },
        ));
        assert!(ui_runtime.handle_back_gesture(
            presentation,
            BackGestureEvent::Progressed {
                edge: BackGestureEdge::Left,
                progress: 1.5,
                touch_x: 120.0,
                touch_y: 80.0,
            },
        ));
        assert_eq!(
            *root_a.events.borrow(),
            vec![
                PredictiveBackEvent::Started,
                PredictiveBackEvent::Progressed(1.0),
            ]
        );

        // Unmount BackRoot A mid-gesture and register BackRoot B: Committed belongs to A
        // and must NOT forward to B or fall back to B's `pop_back`.
        drop(reg_a);
        let root_b = MockBackRoot::new(true);
        let _reg_b = slot.register_back_root(root_b.clone() as Rc<dyn BackParticipant>);

        assert!(!ui_runtime.handle_back_gesture(presentation, BackGestureEvent::Committed));
        assert!(root_b.events.borrow().is_empty());
        assert_eq!(root_b.pop_calls.get(), 0);

        // Start a fresh gesture on BackRoot B, then detach the window mid-gesture:
        // the next gesture call cancels B's active predictive back cleanly.
        assert!(ui_runtime.handle_back_gesture(
            presentation,
            BackGestureEvent::Started {
                edge: BackGestureEdge::Left,
                touch_x: 4.0,
                touch_y: 80.0,
            },
        ));
        ui_runtime
            .presentations
            .get(presentation)
            .expect("primary presentation")
            .window_execution
            .set(WindowExecutionState::Detached);
        assert!(!ui_runtime.handle_back_gesture(
            presentation,
            BackGestureEvent::Progressed {
                edge: BackGestureEdge::Left,
                progress: 0.5,
                touch_x: 90.0,
                touch_y: 80.0,
            },
        ));
        assert_eq!(
            *root_b.events.borrow(),
            vec![PredictiveBackEvent::Started, PredictiveBackEvent::Cancelled]
        );
    }

    #[test]
    fn mouse_back_button_falls_back_to_url_owner_pop_back() {
        let ui_runtime = UiRuntime::for_test();
        ui_runtime
            .attach_root_widget(&flui_widgets::SizedBox::new(40.0, 40.0))
            .expect("root attaches");
        let presentation = ui_runtime.presentation_id();
        let slot = ui_runtime
            .presentations
            .get(presentation)
            .expect("primary presentation")
            .url_owner
            .clone();

        let root = MockBackRoot::new(true);
        let _reg = slot.register_back_root(root.clone() as Rc<dyn BackParticipant>);

        // Commit the first frame so pointer input dispatches immediately.
        let mut sink = crate::testing::ScriptedSink::always_presents();
        assert!(ui_runtime.render_frame(&mut sink));

        let down = flui_platform::PlatformInput::Pointer(
            flui_interaction::events::make_down_event_with_button(
                flui_foundation::geometry::Offset::new(10.0, 10.0),
                flui_interaction::events::PointerKind::Mouse,
                flui_interaction::events::PointerButton::BACK,
            )
            .expect("finite down"),
        );
        let up = flui_platform::PlatformInput::Pointer(
            flui_interaction::events::make_up_event_with_button(
                flui_foundation::geometry::Offset::new(10.0, 10.0),
                flui_interaction::events::PointerKind::Mouse,
                flui_interaction::events::PointerButton::BACK,
            )
            .expect("finite up"),
        );
        ui_runtime.enter(|rt| {
            let _ = rt.handle_input_addressed(presentation, down);
            let _ = rt.handle_input_addressed(presentation, up);
        });
        assert_eq!(
            root.pop_calls.get(),
            1,
            "unhandled mouse Back press must fall back to url_owner.pop_back() once"
        );
    }
}
