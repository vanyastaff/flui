//! Browser history state machines for Web navigation (ADR-0330 §5, ADR-0546).
//! The DOM half is `window::web::history`; URL strategy codecs live in
//! `owner::web_url`.
//!
//! - [`MultiEntryHistory`] mirrors a `Router`'s active flat stack into
//!   multi-entry browser history (`__flui_entry: "multi"`), enabling browser
//!   Back, Forward, history-list jumps, `PopScope` / `NavigationBlocker` veto
//!   rollback, `Router::guard` refusal rollback, and a root sentinel when a
//!   1-entry root `Router` still intercepts Back (a dialog or `PopScope`).
//! - When `stack` is empty (a home app without a `Router`, or a vacant or
//!   unmounted `Router`), [`MultiEntryHistory`] reconciles cleanly with
//!   [`SingleEntryHistory`], keeping at most one sentinel entry above the base
//!   entry while `handles_back` holds.

#![forbid(unsafe_code)]

pub(crate) use crate::owner::web_url::WebUrlStrategy;

/// Tag carried in `PopStateEvent.state` or `NavigationHistoryEntry.getState()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HistoryEntryKind {
    /// FLUI's single-entry base page underneath the sentinel.
    Base,
    /// FLUI's single Back-interception sentinel entry.
    Sentinel,
    /// One entry written by [`MultiEntryHistory`] at session `session`, slot `index`, for `path`.
    Multi {
        session: u64,
        index: usize,
        path: String,
    },
    /// An entry not written by FLUI.
    External,
}

/// One mutation to apply to `window.history` (or `window.navigation`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HistoryCommand {
    /// `history.replaceState({ "__flui_entry": "base" }, "", url)`.
    ReplaceBase { url: Option<String> },
    /// `history.pushState({ "__flui_entry": "sentinel" }, "", url)`.
    PushSentinel { url: Option<String> },
    /// `history.replaceState({ "__flui_entry": "sentinel" }, "", url)`.
    ReplaceSentinel { url: Option<String> },
    /// `history.pushState({ "__flui_entry": "multi", "__flui_session": session, "__flui_index": index, "__flui_path": path }, "", url)`.
    PushMulti {
        session: u64,
        index: usize,
        path: String,
        url: String,
    },
    /// `history.replaceState({ "__flui_entry": "multi", "__flui_session": session, "__flui_index": index, "__flui_path": path }, "", url)`.
    ReplaceMulti {
        session: u64,
        index: usize,
        path: String,
        url: String,
    },
    /// `history.back()` to retreat off an unneeded sentinel entry.
    Back,
    /// `history.go(delta)` for programmatic pop or veto/refusal rollback.
    Go(i32),
}

/// What a browser `popstate` or `navigation` traversal event requires the
/// window to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PopStateOutcome {
    /// Self-triggered or unguarded navigation: apply these history fixups and
    /// notify no handler.
    Commands(Vec<HistoryCommand>),
    /// User-triggered browser Back: ask `WindowHandler::back_requested`.
    RequestBack,
    /// User-triggered browser Forward or multi-step jump to `path`: ask
    /// `WindowHandler::location_requested(path)`.
    NavigateTo { path: String },
}

/// Pure single-entry browser history state machine (home apps without a
/// `Router`, or callers supplying no flat stack).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct SingleEntryHistory {
    wanted_handles_back: bool,
    current_location: Option<String>,
    base_tagged: bool,
    armed: bool,
    retreating: bool,
    awaiting_answer: bool,
    retired: bool,
}

impl SingleEntryHistory {
    /// Create an unarmed history tracker at the page's initial entry.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    const fn is_armed(&self) -> bool {
        self.armed
    }

    const fn is_retreating(&self) -> bool {
        self.retreating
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
            return Vec::new();
        }

        let mut commands = Vec::new();
        if std::mem::take(&mut self.awaiting_answer) {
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

        if kind == HistoryEntryKind::External {
            self.awaiting_answer = false;
        }

        PopStateOutcome::Commands(Vec::new())
    }

    /// Stop mutating browser history after the window closes.
    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.awaiting_answer = false;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingSelfGo {
    session: u64,
    target_cursor: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingTraversal {
    SameSession {
        from_cursor: usize,
        target_cursor: usize,
    },
    ForeignSession,
    RootSentinel,
}

/// Maximum exact unsigned integer representable in a JS `Number` (`2^53 - 1`).
const MAX_JS_SAFE_SESSION: u64 = (1u64 << 53) - 1;

#[cfg(test)]
static NEXT_MULTI_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Normalize an external session ID into a non-zero JS-safe 53-bit integer.
const fn sanitize_session_id(raw: u64) -> u64 {
    let masked = raw & MAX_JS_SAFE_SESSION;
    if masked == 0 { 1 } else { masked }
}

/// Multi-entry browser history state machine (ADR-0546) with automatic
/// reconciliation to and from [`SingleEntryHistory`] when `stack` is empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MultiEntryHistory {
    session_id: u64,
    strategy: WebUrlStrategy,
    single: SingleEntryHistory,
    pending_multi_seed: Option<(bool, Vec<String>)>,
    active_multi: bool,
    entries: Vec<String>,
    cursor: usize,
    last_handles_back: bool,
    root_sentinel_armed: bool,
    root_slot_dirty: bool,
    pending_self_go: Option<PendingSelfGo>,
    pending_target_stack: Option<Vec<String>>,
    awaiting_answer: Option<PendingTraversal>,
    retired: bool,
}

impl MultiEntryHistory {
    /// Create a multi-entry history tracker formatted by `strategy` with a
    /// monotonically increasing test session ID.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn new(strategy: WebUrlStrategy) -> Self {
        let session_id = NEXT_MULTI_SESSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self::with_session_id(strategy, session_id)
    }

    /// Create a multi-entry history tracker formatted by `strategy` with an
    /// explicit `session_id` (on `wasm32`, generated from Web Crypto / time so
    /// entries from before a hard reload never collide with this session's
    /// indices).
    #[must_use]
    pub(crate) fn with_session_id(strategy: WebUrlStrategy, session_id: u64) -> Self {
        Self {
            session_id: sanitize_session_id(session_id),
            strategy,
            single: SingleEntryHistory::new(),
            pending_multi_seed: None,
            active_multi: false,
            entries: Vec::new(),
            cursor: 0,
            last_handles_back: false,
            root_sentinel_armed: false,
            root_slot_dirty: false,
            pending_self_go: None,
            pending_target_stack: None,
            awaiting_answer: None,
            retired: false,
        }
    }

    fn advance_session_id(&mut self) {
        self.session_id = sanitize_session_id(self.session_id.wrapping_add(1));
    }

    #[cfg(test)]
    #[must_use]
    pub(crate) const fn session_id(&self) -> u64 {
        self.session_id
    }

    /// Compute a bounded `i32` delta `to - from`, returning `None` if `0` or
    /// outside `i32` range.
    fn checked_delta(from: usize, to: usize) -> Option<i32> {
        let from_i128 = i128::try_from(from).ok()?;
        let to_i128 = i128::try_from(to).ok()?;
        let delta = i32::try_from(to_i128 - from_i128).ok()?;
        (delta != 0).then_some(delta)
    }

    fn seed_current_slot(&mut self, stack: &[String], handles_back: bool) -> Vec<HistoryCommand> {
        self.entries = stack.to_vec();
        self.cursor = stack.len() - 1;
        self.root_sentinel_armed = false;
        self.root_slot_dirty = false;
        let mut commands = Vec::with_capacity(stack.len() + 1);
        let url_0 = self.strategy.format_url(&stack[0]);
        commands.push(HistoryCommand::ReplaceMulti {
            session: self.session_id,
            index: 0,
            path: stack[0].clone(),
            url: url_0.clone(),
        });
        for (idx, path) in stack.iter().enumerate().skip(1) {
            commands.push(HistoryCommand::PushMulti {
                session: self.session_id,
                index: idx,
                path: path.clone(),
                url: self.strategy.format_url(path),
            });
        }
        if stack.len() == 1 && handles_back {
            self.root_sentinel_armed = true;
            commands.push(HistoryCommand::PushSentinel { url: Some(url_0) });
        }
        commands
    }

    fn reseed_at_current_slot(
        &mut self,
        stack: &[String],
        handles_back: bool,
    ) -> Vec<HistoryCommand> {
        self.advance_session_id();
        self.seed_current_slot(stack, handles_back)
    }

    /// Reconcile browser history to `handles_back`, `location`, and `stack`.
    pub(crate) fn set_state(
        &mut self,
        handles_back: bool,
        location: Option<&str>,
        stack: &[String],
    ) -> Vec<HistoryCommand> {
        if self.retired {
            return Vec::new();
        }
        self.last_handles_back = handles_back;

        if stack.is_empty() {
            self.pending_multi_seed = None;
            if self.active_multi {
                self.active_multi = false;
                self.entries.clear();
                self.cursor = 0;
                self.root_sentinel_armed = false;
                self.root_slot_dirty = false;
                self.pending_self_go = None;
                self.pending_target_stack = None;
                self.awaiting_answer = None;
                self.advance_session_id();
                self.single = SingleEntryHistory::new();
            }
            let formatted = location.map(|loc| self.strategy.format_url(loc));
            return self.single.set_state(handles_back, formatted.as_deref());
        }

        if !self.active_multi {
            if self.single.is_retreating() {
                self.pending_multi_seed = Some((handles_back, stack.to_vec()));
                return Vec::new();
            }
            if self.single.is_armed() {
                let commands = self.single.set_state(false, None);
                self.pending_multi_seed = Some((handles_back, stack.to_vec()));
                return commands;
            }
            self.single = SingleEntryHistory::new();
            self.active_multi = true;
            return self.seed_current_slot(stack, handles_back);
        }

        if self.pending_self_go.is_some() {
            // Remember the full desired stack so a programmatic pop followed by
            // an immediate push reconciles cleanly once `popstate` lands.
            self.pending_target_stack = Some(stack.to_vec());
            return Vec::new();
        }

        if let Some(pending) = self.awaiting_answer.take() {
            return self.resolve_traversal(pending, stack, handles_back);
        }

        self.reconcile_app_edit(stack, handles_back)
    }

    fn resolve_traversal(
        &mut self,
        pending: PendingTraversal,
        stack: &[String],
        handles_back: bool,
    ) -> Vec<HistoryCommand> {
        match pending {
            PendingTraversal::ForeignSession => self.reseed_at_current_slot(stack, handles_back),
            PendingTraversal::RootSentinel => {
                self.cursor = 0;
                self.reconcile_app_edit(stack, handles_back)
            }
            PendingTraversal::SameSession {
                from_cursor,
                target_cursor,
            } => {
                let from_prefix = self.entries.get(..=from_cursor).unwrap_or(&[]);

                // Case 1 (checked FIRST): App vetoed (`PopScope` / `NavigationBlocker`)
                // or refused (`Guard`), keeping the exact stack from before the
                // traversal -> roll browser back to `from_cursor`.
                if stack == from_prefix && target_cursor != from_cursor {
                    if let Some(delta) = Self::checked_delta(target_cursor, from_cursor) {
                        let dest = from_cursor.min(self.entries.len().saturating_sub(1));
                        self.cursor = dest;
                        self.pending_self_go = Some(PendingSelfGo {
                            session: self.session_id,
                            target_cursor: dest,
                        });
                        return vec![HistoryCommand::Go(delta)];
                    }
                    return self.reseed_at_current_slot(stack, handles_back);
                }

                // Case 2: Target cursor is within our known entries and the app
                // accepted the exact prefix `entries[..=target_cursor]`.
                if target_cursor < self.entries.len() && stack == &self.entries[..=target_cursor] {
                    self.cursor = target_cursor;
                    let mut commands = Vec::new();
                    if self.cursor == 0 && self.root_slot_dirty {
                        self.root_slot_dirty = false;
                        commands.push(HistoryCommand::ReplaceMulti {
                            session: self.session_id,
                            index: 0,
                            path: stack[0].clone(),
                            url: self.strategy.format_url(&stack[0]),
                        });
                    }
                    if stack.len() == 1 && handles_back && !self.root_sentinel_armed {
                        self.root_sentinel_armed = true;
                        commands.push(HistoryCommand::PushSentinel {
                            url: Some(self.strategy.format_url(&stack[0])),
                        });
                    }
                    return commands;
                }

                // Case 3: Guard redirected the traversal, or browser landed on an
                // entry within `self.entries` whose depth/content differs from `stack`.
                if target_cursor < self.entries.len() {
                    self.cursor = target_cursor;
                    return self.reconcile_app_edit(stack, handles_back);
                }

                // Case 4: Target cursor exceeded `self.entries.len()`: re-seed all
                // `stack` entries starting from the current browser slot under a
                // rotated `session_id` so every index in `0..stack.len()` corresponds
                // to an actual browser history slot.
                self.reseed_at_current_slot(stack, handles_back)
            }
        }
    }

    fn reconcile_app_edit(&mut self, stack: &[String], handles_back: bool) -> Vec<HistoryCommand> {
        debug_assert!(
            self.cursor < self.entries.len(),
            "BUG: MultiEntryHistory cursor must stay in bounds"
        );

        // Handle edits while sitting on the root sentinel above slot 0.
        if self.root_sentinel_armed {
            debug_assert_eq!(self.cursor, 0, "BUG: root sentinel only arms at cursor 0");
            if stack.len() == 1 {
                let changed = self.entries[0] != stack[0];
                if changed {
                    self.entries[0].clone_from(&stack[0]);
                    self.root_slot_dirty = true;
                }
                if handles_back {
                    return if changed {
                        vec![HistoryCommand::ReplaceSentinel {
                            url: Some(self.strategy.format_url(&stack[0])),
                        }]
                    } else {
                        Vec::new()
                    };
                }
                self.root_sentinel_armed = false;
                self.pending_self_go = Some(PendingSelfGo {
                    session: self.session_id,
                    target_cursor: 0,
                });
                return vec![HistoryCommand::Go(-1)];
            }

            // Stack grew to 2+ entries while browser sits on Slot 1 (Sentinel).
            if stack[0] == self.entries[0] && !self.root_slot_dirty {
                self.root_sentinel_armed = false;
                self.entries.truncate(1);
                let mut commands = Vec::with_capacity(stack.len() - 1);
                self.cursor = 1;
                self.entries.push(stack[1].clone());
                commands.push(HistoryCommand::ReplaceMulti {
                    session: self.session_id,
                    index: 1,
                    path: stack[1].clone(),
                    url: self.strategy.format_url(&stack[1]),
                });
                for path in &stack[2..] {
                    self.cursor += 1;
                    self.entries.push(path.clone());
                    commands.push(HistoryCommand::PushMulti {
                        session: self.session_id,
                        index: self.cursor,
                        path: path.clone(),
                        url: self.strategy.format_url(path),
                    });
                }
                return commands;
            }

            // Root entry also changed: retreat to slot 0 first and apply `stack` on arrival.
            self.root_sentinel_armed = false;
            self.pending_self_go = Some(PendingSelfGo {
                session: self.session_id,
                target_cursor: 0,
            });
            self.pending_target_stack = Some(stack.to_vec());
            return vec![HistoryCommand::Go(-1)];
        }

        let mut prefix_commands = Vec::new();
        if self.cursor == 0 && self.root_slot_dirty {
            self.root_slot_dirty = false;
            self.entries[0].clone_from(&stack[0]);
            prefix_commands.push(HistoryCommand::ReplaceMulti {
                session: self.session_id,
                index: 0,
                path: stack[0].clone(),
                url: self.strategy.format_url(&stack[0]),
            });
        }

        let current_slice = &self.entries[..=self.cursor];
        if stack == current_slice {
            if stack.len() == 1 && handles_back && !self.root_sentinel_armed {
                self.root_sentinel_armed = true;
                prefix_commands.push(HistoryCommand::PushSentinel {
                    url: Some(self.strategy.format_url(&stack[0])),
                });
            }
            return prefix_commands;
        }

        // Pure push(es) above current cursor.
        if stack.len() > self.cursor + 1 && &stack[..=self.cursor] == current_slice {
            self.entries.truncate(self.cursor + 1);
            for path in &stack[self.cursor + 1..] {
                self.cursor += 1;
                self.entries.push(path.clone());
                prefix_commands.push(HistoryCommand::PushMulti {
                    session: self.session_id,
                    index: self.cursor,
                    path: path.clone(),
                    url: self.strategy.format_url(path),
                });
            }
            return prefix_commands;
        }

        // In-place replace or query update at same depth.
        if stack.len() == self.cursor + 1 && stack[..self.cursor] == self.entries[..self.cursor] {
            let top = stack[self.cursor].clone();
            self.entries[self.cursor].clone_from(&top);
            prefix_commands.push(HistoryCommand::ReplaceMulti {
                session: self.session_id,
                index: self.cursor,
                path: top.clone(),
                url: self.strategy.format_url(&top),
            });
            if stack.len() == 1 && handles_back && !self.root_sentinel_armed {
                self.root_sentinel_armed = true;
                prefix_commands.push(HistoryCommand::PushSentinel {
                    url: Some(self.strategy.format_url(&top)),
                });
            }
            return prefix_commands;
        }

        // Programmatic pop(s) matching a strict prefix of our history: use
        // `history.go(-delta)` so the browser's Forward stack stays intact!
        if stack.len() <= self.cursor && stack == &self.entries[..stack.len()] {
            let target_cursor = stack.len() - 1;
            if let Some(delta) = Self::checked_delta(self.cursor, target_cursor) {
                self.cursor = target_cursor;
                self.pending_self_go = Some(PendingSelfGo {
                    session: self.session_id,
                    target_cursor,
                });
                prefix_commands.push(HistoryCommand::Go(delta));
                return prefix_commands;
            }
            return prefix_commands;
        }

        // General divergence (e.g. `go("/other")` or `replace_all(Login)`):
        // find how many bottom entries already match `self.entries[..=self.cursor]`.
        // If an entry strictly below `self.cursor` diverged (or `stack` is shorter
        // than `self.cursor + 1`), retreat to the divergence slot first so every
        // browser slot `0..stack.len()` ends up matching `stack`.
        let common = self.entries[..=self.cursor]
            .iter()
            .zip(stack.iter())
            .take_while(|(a, b)| a == b)
            .count();
        let target_cursor = if common == stack.len() {
            stack.len() - 1
        } else {
            common
        };
        if target_cursor < self.cursor {
            if let Some(delta) = Self::checked_delta(self.cursor, target_cursor) {
                self.cursor = target_cursor;
                self.pending_self_go = Some(PendingSelfGo {
                    session: self.session_id,
                    target_cursor,
                });
                self.pending_target_stack = Some(stack.to_vec());
                prefix_commands.push(HistoryCommand::Go(delta));
                return prefix_commands;
            }
            return prefix_commands;
        }

        // `self.cursor == common`: every slot below `self.cursor` already matches
        // `stack[..self.cursor]`; update `self.cursor` and push any tail.
        if stack.len() > self.cursor + 1 {
            self.entries.truncate(self.cursor + 1);
        }
        let at_cur = stack[self.cursor].clone();
        if self.entries[self.cursor] != at_cur {
            self.entries[self.cursor].clone_from(&at_cur);
            prefix_commands.push(HistoryCommand::ReplaceMulti {
                session: self.session_id,
                index: self.cursor,
                path: at_cur.clone(),
                url: self.strategy.format_url(&at_cur),
            });
        }
        for path in &stack[self.cursor + 1..] {
            self.cursor += 1;
            self.entries.push(path.clone());
            prefix_commands.push(HistoryCommand::PushMulti {
                session: self.session_id,
                index: self.cursor,
                path: path.clone(),
                url: self.strategy.format_url(path),
            });
        }
        if stack.len() == 1 && handles_back && !self.root_sentinel_armed {
            self.root_sentinel_armed = true;
            prefix_commands.push(HistoryCommand::PushSentinel {
                url: Some(self.strategy.format_url(&stack[0])),
            });
        }
        prefix_commands
    }

    /// Handle a browser `popstate` traversal landing on `kind`.
    pub(crate) fn on_popstate(&mut self, kind: HistoryEntryKind) -> PopStateOutcome {
        if self.retired {
            return PopStateOutcome::Commands(Vec::new());
        }
        if !self.active_multi {
            if self.single.is_retreating()
                && let Some((hb, seed_stack)) = self.pending_multi_seed.take()
            {
                let _ = self.single.on_popstate(kind);
                self.single = SingleEntryHistory::new();
                self.active_multi = true;
                return PopStateOutcome::Commands(self.seed_current_slot(&seed_stack, hb));
            }
            return self.single.on_popstate(kind);
        }

        if let Some(expected) = self.pending_self_go {
            let matches_expected = matches!(
                &kind,
                HistoryEntryKind::Multi { session, index, .. }
                    if *session == expected.session && *index == expected.target_cursor
            );
            self.pending_self_go = None;
            if matches_expected {
                self.cursor = expected.target_cursor;
                if let Some(target_stack) = self.pending_target_stack.take() {
                    let commands = self.reconcile_app_edit(&target_stack, self.last_handles_back);
                    return PopStateOutcome::Commands(commands);
                }
                let mut commands = Vec::new();
                if self.cursor == 0 && self.root_slot_dirty {
                    self.root_slot_dirty = false;
                    let p0 = self.entries[0].clone();
                    commands.push(HistoryCommand::ReplaceMulti {
                        session: self.session_id,
                        index: 0,
                        path: p0.clone(),
                        url: self.strategy.format_url(&p0),
                    });
                }
                if self.entries.len() == 1
                    && self.cursor == 0
                    && self.last_handles_back
                    && !self.root_sentinel_armed
                {
                    self.root_sentinel_armed = true;
                    commands.push(HistoryCommand::PushSentinel {
                        url: Some(self.strategy.format_url(&self.entries[0])),
                    });
                }
                return PopStateOutcome::Commands(commands);
            }
            // A different history event arrived while `Go(delta)` was in flight
            // (for example, rapid user Back clicks): clear any stale pending
            // target snapshot and process `kind` as a live traversal.
            self.pending_target_stack = None;
        }

        if self.root_sentinel_armed {
            if kind == HistoryEntryKind::Sentinel {
                return PopStateOutcome::Commands(Vec::new());
            }
            if matches!(
                &kind,
                HistoryEntryKind::Multi { session, index: 0, .. } if *session == self.session_id
            ) {
                self.root_sentinel_armed = false;
                self.awaiting_answer = Some(PendingTraversal::RootSentinel);
                return PopStateOutcome::RequestBack;
            }
            self.root_sentinel_armed = false;
        }

        match kind {
            HistoryEntryKind::Multi {
                session,
                index,
                path,
            } => {
                if session != self.session_id {
                    self.awaiting_answer = Some(PendingTraversal::ForeignSession);
                    return PopStateOutcome::NavigateTo { path };
                }
                if index == self.cursor {
                    return PopStateOutcome::Commands(Vec::new());
                }
                let from_cursor = self.cursor;
                self.awaiting_answer = Some(PendingTraversal::SameSession {
                    from_cursor,
                    target_cursor: index,
                });
                if index.checked_add(1) == Some(from_cursor) {
                    PopStateOutcome::RequestBack
                } else {
                    PopStateOutcome::NavigateTo { path }
                }
            }
            HistoryEntryKind::Sentinel => {
                if self.entries.len() == 1 && self.cursor == 0 && self.last_handles_back {
                    self.root_sentinel_armed = true;
                    PopStateOutcome::Commands(vec![HistoryCommand::ReplaceSentinel {
                        url: Some(self.strategy.format_url(&self.entries[0])),
                    }])
                } else {
                    self.pending_self_go = Some(PendingSelfGo {
                        session: self.session_id,
                        target_cursor: self.cursor,
                    });
                    PopStateOutcome::Commands(vec![HistoryCommand::Go(-1)])
                }
            }
            HistoryEntryKind::External | HistoryEntryKind::Base => {
                self.awaiting_answer = None;
                PopStateOutcome::Commands(Vec::new())
            }
        }
    }

    /// Recover when `window.navigation.traverseTo` rejects its `committed`
    /// promise so `pending_self_go` never wedges future history updates.
    #[cfg_attr(
        not(any(test, target_arch = "wasm32")),
        expect(
            dead_code,
            reason = "called by wasm32 `WebSystemNavigation` and unit tests"
        )
    )]
    pub(crate) fn on_traverse_rejected(&mut self) -> Vec<HistoryCommand> {
        if self.retired || self.pending_self_go.take().is_none() {
            return Vec::new();
        }
        let desired = self
            .pending_target_stack
            .take()
            .unwrap_or_else(|| self.entries[..=self.cursor].to_vec());
        if desired.is_empty() {
            return Vec::new();
        }
        self.reseed_at_current_slot(&desired, self.last_handles_back)
    }

    /// Stop mutating browser history after the window closes.
    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.awaiting_answer = None;
        self.pending_self_go = None;
        self.pending_target_stack = None;
        self.pending_multi_seed = None;
        self.root_sentinel_armed = false;
        self.single.retire();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HistoryCommand, HistoryEntryKind, MultiEntryHistory, PopStateOutcome, SingleEntryHistory,
        WebUrlStrategy,
    };
    use crate::owner::web_url::{history_url, parse_base_href};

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

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn single_entry_history_guards_popstate_and_releases_at_root() {
        let mut history = SingleEntryHistory::new();

        assert_eq!(history.set_state(false, Some("/")), vec![base("/")]);
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![sentinel("/note/1")]
        );
        assert_eq!(
            history.set_state(true, Some("/note/2")),
            vec![HistoryCommand::ReplaceSentinel {
                url: Some("/note/2".to_owned())
            }]
        );

        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![base("/note/1"), sentinel("/note/1")]
        );

        // Pin `External` clearing `awaiting_answer` when `awaiting_answer == true`:
        // 1. Popstate to Base sets `armed = false, awaiting_answer = true`.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::RequestBack
        );
        // 2. Before `set_state` answers, an external popstate clears `awaiting_answer = false`.
        assert_eq!(
            history.on_popstate(HistoryEntryKind::External),
            PopStateOutcome::Commands(Vec::new())
        );
        // 3. Now `set_state(false, Some("/note/1"))` (same location, base already tagged)
        // emits zero commands instead of `ReplaceBase("/note/1")`.
        assert_eq!(
            history.set_state(false, Some("/note/1")),
            Vec::<HistoryCommand>::new()
        );

        // Re-arm and retreat cleanly.
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![sentinel("/note/1")]
        );
        assert_eq!(
            history.set_state(false, Some("/")),
            vec![HistoryCommand::Back]
        );
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::Commands(vec![base("/")])
        );

        assert_eq!(
            history.on_popstate(HistoryEntryKind::Sentinel),
            PopStateOutcome::Commands(vec![HistoryCommand::Back])
        );
        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::Commands(vec![base("/")])
        );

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
    }

    #[test]
    fn dot_segments_are_encoded_and_query_is_preserved() {
        assert_eq!(history_url("/a/./b/../c?x=1"), "/a/%2E/b/%2E%2E/c?x=1");
    }

    #[test]
    fn multi_entry_push_back_forward_and_veto_rollback() {
        let mut h = MultiEntryHistory::new(WebUrlStrategy::default());
        let sid = h.session_id();

        assert_eq!(
            h.set_state(false, Some("/"), &s(&["/"])),
            vec![HistoryCommand::ReplaceMulti {
                session: sid,
                index: 0,
                path: "/".into(),
                url: "/".into(),
            }]
        );

        assert_eq!(
            h.set_state(true, Some("/note/1"), &s(&["/", "/note/1"])),
            vec![HistoryCommand::PushMulti {
                session: sid,
                index: 1,
                path: "/note/1".into(),
                url: "/note/1".into(),
            }]
        );
        assert_eq!(
            h.set_state(true, Some("/note/2"), &s(&["/", "/note/1", "/note/2"])),
            vec![HistoryCommand::PushMulti {
                session: sid,
                index: 2,
                path: "/note/2".into(),
                url: "/note/2".into(),
            }]
        );

        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 1,
                path: "/note/1".into(),
            }),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            h.set_state(true, Some("/note/1"), &s(&["/", "/note/1"])),
            Vec::<HistoryCommand>::new()
        );

        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 2,
                path: "/note/2".into(),
            }),
            PopStateOutcome::NavigateTo {
                path: "/note/2".into()
            }
        );
        assert_eq!(
            h.set_state(true, Some("/note/2"), &s(&["/", "/note/1", "/note/2"])),
            Vec::<HistoryCommand>::new()
        );

        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 1,
                path: "/note/1".into(),
            }),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            h.set_state(true, Some("/note/2"), &s(&["/", "/note/1", "/note/2"])),
            vec![HistoryCommand::Go(1)]
        );
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 2,
                path: "/note/2".into(),
            }),
            PopStateOutcome::Commands(Vec::new())
        );

        assert_eq!(
            h.set_state(true, Some("/note/1"), &s(&["/", "/note/1"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 1,
                path: "/note/1".into(),
            }),
            PopStateOutcome::Commands(Vec::new())
        );

        assert_eq!(
            h.set_state(true, Some("/note/1?tab=2"), &s(&["/", "/note/1?tab=2"])),
            vec![HistoryCommand::ReplaceMulti {
                session: sid,
                index: 1,
                path: "/note/1?tab=2".into(),
                url: "/note/1?tab=2".into(),
            }]
        );
    }

    #[test]
    fn multi_entry_dropdown_jump_and_guard_refusal_rollback() {
        let mut h = MultiEntryHistory::new(WebUrlStrategy::default());
        let sid = h.session_id();
        let _ = h.set_state(true, Some("/c"), &s(&["/", "/a", "/b", "/c"]));

        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/".into() }
        );
        assert_eq!(
            h.set_state(true, Some("/c"), &s(&["/", "/a", "/b", "/c"])),
            vec![HistoryCommand::Go(3)]
        );
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 3,
                path: "/c".into(),
            }),
            PopStateOutcome::Commands(Vec::new())
        );

        h.retire();
        assert_eq!(
            h.set_state(true, Some("/z"), &s(&["/", "/z"])),
            Vec::<HistoryCommand>::new()
        );
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(Vec::new())
        );
    }

    #[test]
    fn multi_entry_foreign_session_and_out_of_bounds_reseed_all_slots_with_rotated_session() {
        // 1. Out-of-bounds `usize::MAX` traversal asserts rotated session ID and full slot commands.
        let mut h = MultiEntryHistory::new(WebUrlStrategy::default());
        let sid_0 = h.session_id();
        assert_eq!(
            h.set_state(false, Some("/"), &s(&["/"])),
            vec![HistoryCommand::ReplaceMulti {
                session: sid_0,
                index: 0,
                path: "/".into(),
                url: "/".into(),
            }]
        );
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid_0,
                index: usize::MAX,
                path: "/x".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/x".into() }
        );
        let commands = h.set_state(true, Some("/x"), &s(&["/", "/x"]));
        let sid_1 = h.session_id();
        assert_ne!(sid_1, sid_0, "out-of-bounds re-seed must rotate session ID");
        assert_eq!(
            commands,
            vec![
                HistoryCommand::ReplaceMulti {
                    session: sid_1,
                    index: 0,
                    path: "/".into(),
                    url: "/".into(),
                },
                HistoryCommand::PushMulti {
                    session: sid_1,
                    index: 1,
                    path: "/x".into(),
                    url: "/x".into(),
                },
            ]
        );
        assert_eq!(
            h.set_state(true, Some("/y"), &s(&["/", "/x", "/y"])),
            vec![HistoryCommand::PushMulti {
                session: sid_1,
                index: 2,
                path: "/y".into(),
                url: "/y".into(),
            }]
        );

        // 2a. `replace_all` followed by Forward onto in-bounds stale slot 1 opening a
        // 4-entry `back_stack` whose root `"/"` diverges from slot 0 `"/login"`: retreats
        // `Go(-1)` to slot 0 first and overwrites `[0: "/", 1: "/a", 2: "/b", 3: "/d"]`!
        let mut ra = MultiEntryHistory::new(WebUrlStrategy::default());
        let ra_sid = ra.session_id();
        let _ = ra.set_state(true, Some("/b"), &s(&["/", "/a", "/b"]));
        assert_eq!(
            ra.set_state(false, Some("/login"), &s(&["/login"])),
            vec![HistoryCommand::Go(-2)]
        );
        assert_eq!(
            ra.on_popstate(HistoryEntryKind::Multi {
                session: ra_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::ReplaceMulti {
                session: ra_sid,
                index: 0,
                path: "/login".into(),
                url: "/login".into(),
            }])
        );
        assert_eq!(
            ra.on_popstate(HistoryEntryKind::Multi {
                session: ra_sid,
                index: 1,
                path: "/d".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/d".into() }
        );
        assert_eq!(
            ra.set_state(true, Some("/d"), &s(&["/", "/a", "/b", "/d"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            ra.on_popstate(HistoryEntryKind::Multi {
                session: ra_sid,
                index: 0,
                path: "/login".into(),
            }),
            PopStateOutcome::Commands(vec![
                HistoryCommand::ReplaceMulti {
                    session: ra_sid,
                    index: 0,
                    path: "/".into(),
                    url: "/".into(),
                },
                HistoryCommand::PushMulti {
                    session: ra_sid,
                    index: 1,
                    path: "/a".into(),
                    url: "/a".into(),
                },
                HistoryCommand::PushMulti {
                    session: ra_sid,
                    index: 2,
                    path: "/b".into(),
                    url: "/b".into(),
                },
                HistoryCommand::PushMulti {
                    session: ra_sid,
                    index: 3,
                    path: "/d".into(),
                    url: "/d".into(),
                },
            ])
        );
        assert_eq!(
            ra.set_state(false, Some("/"), &s(&["/"])),
            vec![HistoryCommand::Go(-3)]
        );

        // 2b. Out-of-bounds Forward (`index >= entries.len()`) opening a 4-entry
        // `back_stack` re-seeds all 4 slots under a rotated session ID so `go("/")`
        // emits `Go(-3)`.
        let mut oob = MultiEntryHistory::new(WebUrlStrategy::default());
        let oob_sid = oob.session_id();
        let _ = oob.set_state(false, Some("/login"), &s(&["/login"]));
        assert_eq!(
            oob.on_popstate(HistoryEntryKind::Multi {
                session: oob_sid,
                index: 5,
                path: "/d".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/d".into() }
        );
        let reseeded = oob.set_state(true, Some("/d"), &s(&["/", "/a", "/b", "/d"]));
        let rotated_sid = oob.session_id();
        assert_ne!(rotated_sid, oob_sid);
        assert_eq!(
            reseeded,
            vec![
                HistoryCommand::ReplaceMulti {
                    session: rotated_sid,
                    index: 0,
                    path: "/".into(),
                    url: "/".into(),
                },
                HistoryCommand::PushMulti {
                    session: rotated_sid,
                    index: 1,
                    path: "/a".into(),
                    url: "/a".into(),
                },
                HistoryCommand::PushMulti {
                    session: rotated_sid,
                    index: 2,
                    path: "/b".into(),
                    url: "/b".into(),
                },
                HistoryCommand::PushMulti {
                    session: rotated_sid,
                    index: 3,
                    path: "/d".into(),
                    url: "/d".into(),
                },
            ]
        );
        assert_eq!(
            oob.set_state(false, Some("/"), &s(&["/"])),
            vec![HistoryCommand::Go(-3)]
        );

        // 3. Foreign-session refusal rewrites current browser slot back to `/login`
        // with a rotated session ID so Forward onto old `(s2_sid, 0)` never drops.
        let mut s2 = MultiEntryHistory::with_session_id(WebUrlStrategy::default(), 9_001);
        let s2_sid = s2.session_id();
        let _ = s2.set_state(false, Some("/login"), &s(&["/login"]));
        assert_eq!(
            s2.on_popstate(HistoryEntryKind::Multi {
                session: 4_001,
                index: 0,
                path: "/secret".into(),
            }),
            PopStateOutcome::NavigateTo {
                path: "/secret".into()
            }
        );
        // Guard refuses `/secret`, keeping `["/login"]`:
        let rollback = s2.set_state(false, Some("/login"), &s(&["/login"]));
        let s3_sid = s2.session_id();
        assert_ne!(s3_sid, s2_sid);
        assert_eq!(
            rollback,
            vec![HistoryCommand::ReplaceMulti {
                session: s3_sid,
                index: 0,
                path: "/login".into(),
                url: "/login".into(),
            }]
        );
        // Clicking Forward onto the old `(s2_sid, index: 0)` slot is now treated
        // as foreign rather than dropped on `index == self.cursor`!
        assert_eq!(
            s2.on_popstate(HistoryEntryKind::Multi {
                session: s2_sid,
                index: 0,
                path: "/login".into(),
            }),
            PopStateOutcome::NavigateTo {
                path: "/login".into()
            }
        );
    }

    #[test]
    fn multi_entry_ticketed_self_go_traverse_rejection_and_guard_redirects() {
        // 1. Rapid double-Back while `Go(+1)` rollback is in flight does NOT swallow
        // the user's `popstate(index: 0)` because `PendingSelfGo` checks `(session, target_cursor)`.
        let mut h = MultiEntryHistory::new(WebUrlStrategy::default());
        let sid = h.session_id();
        let _ = h.set_state(true, Some("/b"), &s(&["/", "/a", "/b"]));
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 1,
                path: "/a".into(),
            }),
            PopStateOutcome::RequestBack
        );
        // Vetoed -> emits `Go(+1)` targeting cursor 2.
        assert_eq!(
            h.set_state(true, Some("/b"), &s(&["/", "/a", "/b"])),
            vec![HistoryCommand::Go(1)]
        );
        // User clicks Back again to index 0 before `Go(+1)` lands: must NOT be swallowed!
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/".into() }
        );
        // Vetoed again -> rolls back `Go(+2)` to cursor 2!
        assert_eq!(
            h.set_state(true, Some("/b"), &s(&["/", "/a", "/b"])),
            vec![HistoryCommand::Go(2)]
        );

        // 2. `navigation.traverseTo` rejection clears `pending_self_go` and re-seeds cleanly.
        let rejected_fixup = h.on_traverse_rejected();
        let rotated = h.session_id();
        assert_ne!(rotated, sid);
        assert_eq!(
            rejected_fixup,
            vec![
                HistoryCommand::ReplaceMulti {
                    session: rotated,
                    index: 0,
                    path: "/".into(),
                    url: "/".into(),
                },
                HistoryCommand::PushMulti {
                    session: rotated,
                    index: 1,
                    path: "/a".into(),
                    url: "/a".into(),
                },
                HistoryCommand::PushMulti {
                    session: rotated,
                    index: 2,
                    path: "/b".into(),
                    url: "/b".into(),
                },
            ]
        );
        // Future `set_state` edits are NOT wedged.
        assert_eq!(
            h.set_state(true, Some("/c"), &s(&["/", "/a", "/b", "/c"])),
            vec![HistoryCommand::PushMulti {
                session: rotated,
                index: 3,
                path: "/c".into(),
                url: "/c".into(),
            }]
        );

        // 3. Duplicate consecutive URLs, concurrent push during `Go`, and guard redirects.
        let mut dup = MultiEntryHistory::new(WebUrlStrategy::default());
        let dup_sid = dup.session_id();
        let _ = dup.set_state(true, Some("/a"), &s(&["/", "/a", "/a"]));
        assert_eq!(
            dup.on_popstate(HistoryEntryKind::Multi {
                session: dup_sid,
                index: 1,
                path: "/a".into(),
            }),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            dup.set_state(true, Some("/a"), &s(&["/", "/a", "/a"])),
            vec![HistoryCommand::Go(1)]
        );

        let mut inflight = MultiEntryHistory::new(WebUrlStrategy::default());
        let inf_sid = inflight.session_id();
        let _ = inflight.set_state(true, Some("/b"), &s(&["/", "/a", "/b"]));
        assert_eq!(
            inflight.set_state(false, Some("/login"), &s(&["/login"])),
            vec![HistoryCommand::Go(-2)]
        );
        assert_eq!(
            inflight.set_state(true, Some("/signup"), &s(&["/login", "/signup"])),
            Vec::<HistoryCommand>::new()
        );
        assert_eq!(
            inflight.on_popstate(HistoryEntryKind::Multi {
                session: inf_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![
                HistoryCommand::ReplaceMulti {
                    session: inf_sid,
                    index: 0,
                    path: "/login".into(),
                    url: "/login".into(),
                },
                HistoryCommand::PushMulti {
                    session: inf_sid,
                    index: 1,
                    path: "/signup".into(),
                    url: "/signup".into(),
                },
            ])
        );
    }

    #[test]
    fn multi_entry_reconciles_single_to_multi_and_multi_to_single_and_root_sentinel() {
        // 1. Armed `SingleEntryHistory` retreats off its sentinel before seeding `MultiEntryHistory`.
        let mut h = MultiEntryHistory::new(WebUrlStrategy::default());
        assert_eq!(h.set_state(false, Some("/"), &[]), vec![base("/")]);
        assert_eq!(h.set_state(true, Some("/"), &[]), vec![sentinel("/")]);

        // Router mounts with `["/", "/feed"]` while `single` is armed on `[Base, Sentinel]`:
        // retreats off `Sentinel` first, then seeds `[Multi(0), Multi(1)]` when `Back` lands!
        assert_eq!(
            h.set_state(true, Some("/feed"), &s(&["/", "/feed"])),
            vec![HistoryCommand::Back]
        );
        let sid = h.session_id();
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::Commands(vec![
                HistoryCommand::ReplaceMulti {
                    session: sid,
                    index: 0,
                    path: "/".into(),
                    url: "/".into(),
                },
                HistoryCommand::PushMulti {
                    session: sid,
                    index: 1,
                    path: "/feed".into(),
                    url: "/feed".into(),
                },
            ])
        );

        // 2. Unmounting `Router` (`stack = &[]`, `handles_back = true`) switches cleanly back to `SingleEntryHistory`.
        assert_eq!(
            h.set_state(true, None, &[]),
            vec![
                HistoryCommand::ReplaceBase { url: None },
                HistoryCommand::PushSentinel { url: None },
            ]
        );
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::RequestBack
        );

        // 3. 1-entry root `Router` with `handles_back = true` (dialog or `PopScope`) arms a root sentinel!
        let mut root_guarded = MultiEntryHistory::new(WebUrlStrategy::default());
        let rsid = root_guarded.session_id();
        assert_eq!(
            root_guarded.set_state(true, Some("/"), &s(&["/"])),
            vec![
                HistoryCommand::ReplaceMulti {
                    session: rsid,
                    index: 0,
                    path: "/".into(),
                    url: "/".into(),
                },
                HistoryCommand::PushSentinel {
                    url: Some("/".into()),
                },
            ]
        );
        // Browser Back from sentinel onto slot 0 triggers `RequestBack` instead of unloading!
        assert_eq!(
            root_guarded.on_popstate(HistoryEntryKind::Multi {
                session: rsid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::RequestBack
        );
        // `PopScope(can_pop: false)` vetoes (`handles_back` stays `true`): re-pushes sentinel!
        assert_eq!(
            root_guarded.set_state(true, Some("/"), &s(&["/"])),
            vec![HistoryCommand::PushSentinel {
                url: Some("/".into()),
            }]
        );
        // Pushing a 2nd route while root sentinel is armed overwrites Slot 1 in place with `ReplaceMulti(1)`!
        assert_eq!(
            root_guarded.set_state(true, Some("/detail"), &s(&["/", "/detail"])),
            vec![HistoryCommand::ReplaceMulti {
                session: rsid,
                index: 1,
                path: "/detail".into(),
                url: "/detail".into(),
            }]
        );
    }

    #[test]
    fn web_url_strategy_base_href_origin_file_segments_and_cold_start_rewrite() {
        let origin = Some("https://example.com");
        assert_eq!(parse_base_href("/", origin), "");
        assert_eq!(parse_base_href("./", origin), "");
        assert_eq!(parse_base_href(".", origin), "");
        assert_eq!(parse_base_href("./app/", origin), "/app");
        assert_eq!(parse_base_href("/app/", origin), "/app");
        assert_eq!(parse_base_href("/app/index.html", origin), "/app");
        assert_eq!(parse_base_href("/index.html", origin), "");
        assert_eq!(parse_base_href("index.html", origin), "");
        assert_eq!(parse_base_href("/app/sub/../", origin), "/app");
        assert_eq!(
            parse_base_href("https://example.com/sub/app/", origin),
            "/sub/app"
        );
        assert_eq!(
            parse_base_href("https://example.com:443/sub/app/index.html", origin),
            "/sub/app"
        );
        assert_eq!(parse_base_href("//example.com/app/", origin), "/app");
        assert_eq!(parse_base_href("https://example.com//app/", origin), "/app");
        assert_eq!(parse_base_href("https://example.com?a=/b", origin), "");
        assert_eq!(parse_base_href("https://example.com#a/b", origin), "");

        // Cross-origin `<base href>` (CDN asset base) MUST be ignored!
        assert_eq!(
            parse_base_href(
                "https://cdn.example.com/static/",
                Some("https://app.example.com")
            ),
            ""
        );
        assert_eq!(
            parse_base_href("//cdn.example.com/static/", Some("https://app.example.com")),
            ""
        );
        assert_eq!(
            parse_base_href(
                "http://app.example.com/static/",
                Some("https://app.example.com")
            ),
            ""
        );
        assert_eq!(parse_base_href("data:text/plain,hello", origin), "");

        // Default `Path { base_path: "" }` preserves `location.href` verbatim (including `#top`, ADR-0330 §5).
        let default_path = WebUrlStrategy::default();
        let raw_href = "https://notes.example.com:8443/note/3?from=mail#top";
        assert_eq!(default_path.rewrite_initial_href(raw_href), raw_href);

        let sub = WebUrlStrategy::from_base_href(Some("https://example.com/app/"), origin);
        assert_eq!(sub.format_url("/"), "/app/");
        assert_eq!(sub.format_url("/note/1?q=rust"), "/app/note/1?q=rust");
        assert_eq!(
            sub.parse_location("/app/note/1", "?q=rust", ""),
            "/note/1?q=rust"
        );
        assert_eq!(sub.parse_location("/app", "", ""), "/");
        assert_eq!(sub.parse_location("/application", "", ""), "/application");
        assert_eq!(
            sub.rewrite_initial_href("https://example.com/app/note/1?q=rust#top"),
            "https://example.com/note/1?q=rust#top"
        );

        let hash = WebUrlStrategy::Hash;
        assert_eq!(hash.format_url("/"), "#/");
        assert_eq!(hash.format_url("/note/42?a=1"), "#/note/42?a=1");
        assert_eq!(
            hash.parse_location("/index.html", "", "#/note/42?a=1"),
            "/note/42?a=1"
        );
        assert_eq!(
            hash.parse_location("/index.html", "", "#/note/42?a=1#section"),
            "/note/42?a=1"
        );
        assert_eq!(hash.parse_location("/index.html", "", "#section"), "/");
        assert_eq!(hash.parse_location("/index.html", "", ""), "/");
        assert_eq!(
            hash.rewrite_initial_href("https://example.com/dir/index.html#/note/42?a=1"),
            "https://example.com/note/42?a=1"
        );
    }
}
