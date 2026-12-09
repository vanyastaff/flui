//! Browser single-entry history state machine for Web system Back navigation
//! (ADR-0330 §5). The DOM half is `window::web::history`.
//!
//! While the presentation's active route tree reports `handles_back == true`,
//! the window keeps at most one sentinel entry above its base entry in
//! `window.history`. Browser Back pops that sentinel onto the base entry and
//! delivers `popstate`: the window asks its handler for a system Back
//! (`WindowHandler::back_requested`), and the runtime answers with the state
//! the pop left (`set_state`), even when it did not change, which re-arms the
//! sentinel while `handles_back` still holds (a third page popped to a second,
//! or a `PopScope(can_pop: false)` that refused the pop). When programmatic
//! navigation returns to the root route (`handles_back == false`) while the
//! sentinel is on top, the window retreats past it with `history.back()` and
//! ignores its own `popstate`, so the next browser Back leaves the page in one
//! click.

#![forbid(unsafe_code)]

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
    /// Self-triggered or unguarded navigation: apply these history fixups and
    /// ask for no system Back.
    Commands(Vec<HistoryCommand>),
    /// User-triggered browser Back while `handles_back` held: ask the window's
    /// handler for a system Back. The next [`SingleEntryHistory::set_state`]
    /// completes the turn.
    RequestBack,
}

/// Pure single-entry browser history state machine.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct SingleEntryHistory {
    wanted_handles_back: bool,
    current_location: Option<String>,
    base_tagged: bool,
    armed: bool,
    retreating: bool,
    /// A user popstate asked for a system Back and the runtime has not answered
    /// yet with `set_state`: the sentinel the browser popped is pushed again
    /// then, if Back is still handled.
    awaiting_answer: bool,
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
        self.current_location = next_location;

        if self.retreating {
            // The in-flight `history.back()` lands on the base entry; its
            // `popstate` reconciles `wanted_handles_back` and `current_location`.
            return Vec::new();
        }

        let mut commands = Vec::new();
        if std::mem::take(&mut self.awaiting_answer) {
            // The browser popped the sentinel: the base entry is current.
            self.base_tagged = true;
            commands.push(HistoryCommand::ReplaceBase {
                url: self.current_location.clone(),
            });
            if handles_back {
                self.armed = true;
                commands.push(HistoryCommand::PushSentinel {
                    url: self.current_location.clone(),
                });
            }
            return commands;
        }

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
                if !self.base_tagged {
                    self.base_tagged = true;
                    commands.push(HistoryCommand::ReplaceBase { url: None });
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
                self.retreating = true;
                commands.push(HistoryCommand::Back);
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
                self.awaiting_answer = true;
                return PopStateOutcome::RequestBack;
            }
        }

        PopStateOutcome::Commands(Vec::new())
    }

    /// Stop mutating browser history after the window closes.
    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.awaiting_answer = false;
    }
}

#[cfg(test)]
mod tests {
    use super::{HistoryCommand, HistoryEntryKind, PopStateOutcome, SingleEntryHistory};

    fn base(url: &str) -> HistoryCommand {
        HistoryCommand::ReplaceBase {
            url: Some(url.to_owned()),
        }
    }

    fn sentinel(url: &str) -> HistoryCommand {
        HistoryCommand::PushSentinel {
            url: Some(url.to_owned()),
        }
    }

    #[test]
    fn single_entry_history_guards_popstate_and_releases_at_root() {
        let mut history = SingleEntryHistory::new();

        // Initial root page `/` replaces the base entry without pushing a sentinel.
        assert_eq!(history.set_state(false, Some("/")), vec![base("/")]);

        // Navigating to `/note/1` pushes exactly one sentinel entry.
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![sentinel("/note/1")]
        );
        // Deeper navigation replaces it instead of pushing a second.
        assert_eq!(
            history.set_state(true, Some("/note/2")),
            vec![HistoryCommand::ReplaceSentinel {
                url: Some("/note/2".to_owned())
            }]
        );

        // Browser Back pops the sentinel and asks for a system Back; the
        // runtime's answer (popped to `/note/1`, still handling Back) re-arms.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![base("/note/1"), sentinel("/note/1")]
        );

        // A `PopScope(can_pop: false)` refusal answers with the same state,
        // which the runtime sends again: the sentinel is armed again.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![base("/note/1"), sentinel("/note/1")]
        );

        // Programmatic pop back to root retreats off the sentinel with
        // `history.back()`, and ignores its own `popstate`.
        assert_eq!(
            history.set_state(false, Some("/")),
            vec![HistoryCommand::Back]
        );
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::Commands(vec![base("/")])
        );

        // A later external `popstate` at root asks for no system Back.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::External),
            PopStateOutcome::Commands(Vec::new())
        );

        // Browser Forward onto a stale sentinel while at root retreats again.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Sentinel),
            PopStateOutcome::Commands(vec![HistoryCommand::Back])
        );
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::Commands(vec![base("/")])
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

    /// A Router that unmounts reports no location: the stale path is not
    /// written back into the history afterwards.
    #[test]
    fn a_removed_location_is_not_written_again() {
        let mut history = SingleEntryHistory::new();
        assert_eq!(
            history.set_state(false, Some("/note/1")),
            vec![base("/note/1")]
        );
        assert_eq!(
            history.set_state(false, None),
            vec![HistoryCommand::ReplaceBase { url: None }]
        );
        assert_eq!(history.set_state(false, None), Vec::<HistoryCommand>::new());
        assert_eq!(
            history.set_state(true, None),
            vec![HistoryCommand::PushSentinel { url: None }]
        );
    }
}
