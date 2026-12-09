//! Browser single-entry history state machine and `popstate` bridge for Web
//! system Back navigation (ADR-0330 §5).
//!
//! While the presentation's active route tree reports `handles_back == true`,
//! the window maintains at most one sentinel entry above its base entry in
//! `window.history`. Clicking browser Back pops that sentinel onto the base
//! entry, delivering `popstate`: the window invokes its system-Back handler,
//! and if `handles_back` still holds after the pop (for example, popping from a
//! third page to a second, or a `PopScope(can_pop: false)` vetoing the pop),
//! re-arms the single sentinel entry. When programmatic navigation returns to
//! the root route (`handles_back == false`) while the sentinel is still on top,
//! the window retreats past the sentinel via `history.back()` with a
//! self-triggered `popstate` guard so the next browser Back leaves the page to
//! external site history in a single click.

#[forbid(unsafe_code)]
pub(crate) mod state {
    /// Tag carried in `PopStateEvent.state` (`{ "__flui_entry": "base" | "sentinel" }`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum HistoryEntryKind {
        /// FLUI's base page entry underneath the sentinel.
        Base,
        /// FLUI's single Back-interception sentinel entry.
        Sentinel,
        /// An entry not written by FLUI.
        External,
    }

    /// One mutation to apply to `window.history`.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum HistoryCommand {
        /// `history.replaceState({ "__flui_entry": "base" }, "", url)`.
        ReplaceBase { url: Option<String> },
        /// `history.pushState({ "__flui_entry": "sentinel" }, "", url)`.
        PushSentinel { url: Option<String> },
        /// `history.replaceState({ "__flui_entry": "sentinel" }, "", url)`.
        ReplaceSentinel { url: Option<String> },
        /// `history.back()` to retreat off an unneeded sentinel entry.
        Back,
    }

    /// What a `popstate` event requires the window to do.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum PopStateOutcome {
        /// Self-triggered or unguarded navigation: apply these history fixups
        /// and do not invoke the presentation's Back handler.
        Commands(Vec<HistoryCommand>),
        /// User-triggered browser Back while `handles_back` held: run the
        /// presentation's Back handler, then call
        /// [`SingleEntryHistory::finish_popstate`].
        InvokeBackHandler,
    }

    /// Pure single-entry browser history state machine.
    #[derive(Debug, Default, Clone, PartialEq, Eq)]
    pub(crate) struct SingleEntryHistory {
        wanted_handles_back: bool,
        current_location: Option<String>,
        base_tagged: bool,
        armed: bool,
        retreating: bool,
        handling_popstate: bool,
        retired: bool,
    }

    impl SingleEntryHistory {
        /// Create an unarmed history tracker at the page's initial entry.
        #[must_use]
        pub(crate) fn new() -> Self {
            Self::default()
        }

        /// Update the route tree's reported `handles_back` and `location`,
        /// returning the `window.history` commands to execute now.
        pub(crate) fn set_state(
            &mut self,
            handles_back: bool,
            location: Option<&str>,
        ) -> Vec<HistoryCommand> {
            if self.retired {
                return Vec::new();
            }
            let next_location = location.map(str::to_owned);
            let location_changed = self.current_location != next_location;
            self.wanted_handles_back = handles_back;
            if next_location.is_some() {
                self.current_location = next_location;
            }

            if self.retreating {
                // Wait for the in-flight `history.back()` `popstate` to land on
                // the base entry; `on_popstate` reconciles `wanted_handles_back`
                // and `current_location` once it arrives.
                return Vec::new();
            }

            let mut commands = Vec::new();
            match (self.armed, handles_back) {
                (false, false) => {
                    if !self.base_tagged || location_changed {
                        self.base_tagged = true;
                        commands.push(HistoryCommand::ReplaceBase {
                            url: self.current_location.clone(),
                        });
                    }
                }
                (false, true) => {
                    if !self.base_tagged || self.handling_popstate {
                        self.base_tagged = true;
                        commands.push(HistoryCommand::ReplaceBase {
                            url: if self.handling_popstate {
                                self.current_location.clone()
                            } else {
                                None
                            },
                        });
                    }
                    self.armed = true;
                    commands.push(HistoryCommand::PushSentinel {
                        url: self.current_location.clone(),
                    });
                }
                (true, true) => {
                    if location_changed {
                        commands.push(HistoryCommand::ReplaceSentinel {
                            url: self.current_location.clone(),
                        });
                    }
                }
                (true, false) => {
                    self.armed = false;
                    if self.handling_popstate {
                        self.base_tagged = true;
                        commands.push(HistoryCommand::ReplaceBase {
                            url: self.current_location.clone(),
                        });
                    } else {
                        self.retreating = true;
                        commands.push(HistoryCommand::Back);
                    }
                }
            }
            commands
        }

        /// Handle a browser `popstate` event whose `event.state` carried `kind`.
        pub(crate) fn on_popstate(&mut self, kind: HistoryEntryKind) -> PopStateOutcome {
            if self.retired {
                return PopStateOutcome::Commands(Vec::new());
            }
            if self.retreating {
                self.retreating = false;
                let mut commands = Vec::new();
                self.base_tagged = true;
                commands.push(HistoryCommand::ReplaceBase {
                    url: self.current_location.clone(),
                });
                if self.wanted_handles_back {
                    self.armed = true;
                    commands.push(HistoryCommand::PushSentinel {
                        url: self.current_location.clone(),
                    });
                }
                return PopStateOutcome::Commands(commands);
            }

            if kind == HistoryEntryKind::Sentinel {
                // Browser Forward moved onto a sentinel entry.
                if self.wanted_handles_back {
                    self.armed = true;
                    return PopStateOutcome::Commands(vec![HistoryCommand::ReplaceSentinel {
                        url: self.current_location.clone(),
                    }]);
                }
                self.armed = false;
                self.retreating = true;
                return PopStateOutcome::Commands(vec![HistoryCommand::Back]);
            }

            if self.armed {
                self.armed = false;
                if self.wanted_handles_back {
                    self.handling_popstate = true;
                    return PopStateOutcome::InvokeBackHandler;
                }
            }

            PopStateOutcome::Commands(Vec::new())
        }

        /// Complete a [`PopStateOutcome::InvokeBackHandler`] turn after the
        /// presentation's Back handler returned. Re-arms the sentinel when
        /// `handles_back` remained `true` (including when a `PopScope` vetoed
        /// the pop without changing the reported state).
        pub(crate) fn finish_popstate(&mut self) -> Vec<HistoryCommand> {
            self.handling_popstate = false;
            if self.retired {
                return Vec::new();
            }
            if self.wanted_handles_back && !self.armed && !self.retreating {
                self.base_tagged = true;
                self.armed = true;
                return vec![
                    HistoryCommand::ReplaceBase {
                        url: self.current_location.clone(),
                    },
                    HistoryCommand::PushSentinel {
                        url: self.current_location.clone(),
                    },
                ];
            }
            Vec::new()
        }

        /// Stop mutating browser history after the window closes.
        pub(crate) fn retire(&mut self) {
            self.retired = true;
            self.handling_popstate = false;
        }
    }
}

#[cfg(target_arch = "wasm32")]
#[expect(
    unsafe_code,
    reason = "`wasm-bindgen` JS interop reads and writes `window.history` state objects"
)]
pub(crate) mod web {
    use std::cell::RefCell;
    use std::rc::Rc;

    use flui_platform::{PlatformSystemNavigation, SystemNavigationState};
    use wasm_bindgen::{JsCast, JsValue};

    use super::state::{HistoryCommand, HistoryEntryKind, PopStateOutcome, SingleEntryHistory};

    const ENTRY_KEY: &str = "__flui_entry";
    const ENTRY_BASE: &str = "base";
    const ENTRY_SENTINEL: &str = "sentinel";

    /// Owner-local system-navigation facet for `WebWindow`.
    #[derive(Default)]
    pub(crate) struct WebSystemNavigation {
        history: RefCell<SingleEntryHistory>,
        back_handler: RefCell<Option<Rc<dyn Fn()>>>,
    }

    impl WebSystemNavigation {
        pub(crate) fn new() -> Rc<Self> {
            Rc::new(Self {
                history: RefCell::new(SingleEntryHistory::new()),
                back_handler: RefCell::new(None),
            })
        }

        /// Handle a `window` `popstate` event.
        pub(crate) fn handle_popstate(&self, event: &web_sys::Event) {
            let kind = entry_kind_of(event);
            let outcome = self.history.borrow_mut().on_popstate(kind);
            match outcome {
                PopStateOutcome::Commands(commands) => apply_commands(&commands),
                PopStateOutcome::InvokeBackHandler => {
                    let handler = self.back_handler.borrow().clone();
                    if let Some(handler) = handler {
                        handler();
                    }
                    let follow_up = self.history.borrow_mut().finish_popstate();
                    apply_commands(&follow_up);
                }
            }
        }

        /// Release the back handler and stop writing browser history on close.
        pub(crate) fn retire(&self) {
            self.history.borrow_mut().retire();
            let old = self.back_handler.borrow_mut().take();
            drop(old);
        }
    }

    impl PlatformSystemNavigation for WebSystemNavigation {
        fn set_state(&self, state: &SystemNavigationState) {
            let commands = self
                .history
                .borrow_mut()
                .set_state(state.handles_back, state.location.as_deref());
            apply_commands(&commands);
        }

        fn set_back_handler(&self, handler: Option<Rc<dyn Fn()>>) {
            let old = std::mem::replace(&mut *self.back_handler.borrow_mut(), handler);
            drop(old);
        }
    }

    fn entry_kind_of(event: &web_sys::Event) -> HistoryEntryKind {
        let state = event
            .dyn_ref::<web_sys::PopStateEvent>()
            .map(web_sys::PopStateEvent::state)
            .or_else(|| js_sys::Reflect::get(event, &JsValue::from_str("state")).ok());
        let Some(state) = state.filter(|val| val.is_object()) else {
            return HistoryEntryKind::External;
        };
        let tag = js_sys::Reflect::get(&state, &JsValue::from_str(ENTRY_KEY))
            .ok()
            .and_then(|val| val.as_string());
        match tag.as_deref() {
            Some(ENTRY_BASE) => HistoryEntryKind::Base,
            Some(ENTRY_SENTINEL) => HistoryEntryKind::Sentinel,
            _ => HistoryEntryKind::External,
        }
    }

    fn state_object(tag: &str) -> JsValue {
        let obj = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&obj, &JsValue::from_str(ENTRY_KEY), &JsValue::from_str(tag));
        obj.into()
    }

    fn browser_history() -> Option<web_sys::History> {
        let window = web_sys::window()?;
        let prop = js_sys::Reflect::get(&window, &JsValue::from_str("history")).ok()?;
        if prop.is_null() || prop.is_undefined() {
            return None;
        }
        window.history().ok()
    }

    fn apply_commands(commands: &[HistoryCommand]) {
        if commands.is_empty() {
            return;
        }
        let Some(history) = browser_history() else {
            return;
        };
        for command in commands {
            match command {
                HistoryCommand::ReplaceBase { url } => {
                    let state = state_object(ENTRY_BASE);
                    if history
                        .replace_state_with_url(&state, "", url.as_deref())
                        .is_err()
                    {
                        let _ = history.replace_state(&state, "");
                    }
                }
                HistoryCommand::PushSentinel { url } => {
                    let state = state_object(ENTRY_SENTINEL);
                    if history
                        .push_state_with_url(&state, "", url.as_deref())
                        .is_err()
                    {
                        let _ = history.push_state(&state, "");
                    }
                }
                HistoryCommand::ReplaceSentinel { url } => {
                    let state = state_object(ENTRY_SENTINEL);
                    if history
                        .replace_state_with_url(&state, "", url.as_deref())
                        .is_err()
                    {
                        let _ = history.replace_state(&state, "");
                    }
                }
                HistoryCommand::Back => {
                    let _ = history.back();
                }
            }
        }
    }
}

#[cfg(test)]
#[forbid(unsafe_code)]
mod tests {
    use super::state::{HistoryCommand, HistoryEntryKind, PopStateOutcome, SingleEntryHistory};

    #[test]
    fn single_entry_history_guards_popstate_and_releases_at_root() {
        let mut history = SingleEntryHistory::new();

        // Initial root page `/` replaces the base entry without pushing a sentinel.
        assert_eq!(
            history.set_state(false, Some("/")),
            vec![HistoryCommand::ReplaceBase {
                url: Some("/".to_owned()),
            }]
        );

        // Navigating to `/note/1` pushes exactly one sentinel entry.
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![HistoryCommand::PushSentinel {
                url: Some("/note/1".to_owned()),
            }]
        );

        // Navigating deeper to `/note/2` replaces the existing sentinel in place.
        assert_eq!(
            history.set_state(true, Some("/note/2")),
            vec![HistoryCommand::ReplaceSentinel {
                url: Some("/note/2".to_owned()),
            }]
        );

        // Browser Back from `/note/2` pops the sentinel onto Base and invokes
        // the Back handler; popping to `/note/1` keeps `handles_back = true`
        // and re-arms the sentinel.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::InvokeBackHandler
        );
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![
                HistoryCommand::ReplaceBase {
                    url: Some("/note/1".to_owned()),
                },
                HistoryCommand::PushSentinel {
                    url: Some("/note/1".to_owned()),
                },
            ]
        );
        assert_eq!(history.finish_popstate(), Vec::<HistoryCommand>::new());

        // A `PopScope(can_pop: false)` veto leaves state unchanged during
        // `InvokeBackHandler`; `finish_popstate` still re-arms the sentinel.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::InvokeBackHandler
        );
        assert_eq!(
            history.finish_popstate(),
            vec![
                HistoryCommand::ReplaceBase {
                    url: Some("/note/1".to_owned()),
                },
                HistoryCommand::PushSentinel {
                    url: Some("/note/1".to_owned()),
                },
            ]
        );

        // Programmatic pop back to root (`/`, `handles_back = false`) retreats
        // off the sentinel with `history.back()`, and ignores its own `popstate`.
        assert_eq!(
            history.set_state(false, Some("/")),
            vec![HistoryCommand::Back]
        );
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::Commands(vec![HistoryCommand::ReplaceBase {
                url: Some("/".to_owned()),
            }])
        );

        // Subsequent external `popstate` at root does not invoke FLUI's Back handler.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::External),
            PopStateOutcome::Commands(Vec::new())
        );

        // Once retired, neither `set_state` nor `popstate` mutates history.
        history.retire();
        assert_eq!(
            history.set_state(true, Some("/note/9")),
            Vec::<HistoryCommand>::new()
        );
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::Commands(Vec::new())
        );
    }
}
