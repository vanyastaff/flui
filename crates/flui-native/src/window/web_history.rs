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

use std::collections::VecDeque;
use std::num::NonZeroU64;

use flui_foundation::IdMint;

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

    /// A tracker of a page that was reloaded on its sentinel: the base is the
    /// entry below, and the sentinel is used or left as one of its own.
    #[must_use]
    fn on_sentinel() -> Self {
        Self {
            base_tagged: true,
            armed: true,
            ..Self::default()
        }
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
    ticket: NonZeroU64,
    session: u64,
    target_cursor: usize,
    delta: i32,
    via_navigation_api: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingTargetStack {
    stack: Vec<String>,
    is_rollback: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PendingTraversal {
    SameSession {
        prior_stack: Vec<String>,
        target_cursor: usize,
        landed_path: String,
    },
    ForeignSession,
    RootSentinel,
}

/// Maximum exact unsigned integer representable in a JS `Number` (`2^53 - 1`).
const MAX_JS_SAFE_SESSION: u64 = (1u64 << 53) - 1;
/// Bounded ring of observed foreign session IDs so session rotation never
/// collides with a foreign history entry already present in the tab.
const MAX_SEEN_FOREIGN_SESSIONS: usize = 64;

#[cfg(test)]
static NEXT_MULTI_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Normalize an external session ID into a non-zero JS-safe 53-bit integer.
const fn sanitize_session_id(raw: u64) -> u64 {
    let masked = raw & MAX_JS_SAFE_SESSION;
    if masked == 0 { 1 } else { masked }
}

/// Multi-entry browser history state machine (ADR-0546) with automatic
/// reconciliation to and from [`SingleEntryHistory`] when `stack` is empty.
#[derive(Debug)]
pub(crate) struct MultiEntryHistory {
    session_id: u64,
    session_mint: IdMint<NonZeroU64>,
    traverse_mint: IdMint<NonZeroU64>,
    seen_foreign_sessions: VecDeque<u64>,
    initial_reload_entry: Option<(u64, usize, String)>,
    strategy: WebUrlStrategy,
    single: SingleEntryHistory,
    pending_multi_seed: Option<(bool, Vec<String>)>,
    pending_single_handoff: Option<(bool, Option<String>)>,
    active_multi: bool,
    entries: Vec<String>,
    last_stack: Vec<String>,
    /// The browser's actual slot index in `self.session_id` (updated only on
    /// synchronous `ReplaceMulti`/`PushMulti` writes or confirmed `on_popstate`
    /// arrivals, never prematurely before an asynchronous `Go(delta)` lands).
    cursor: usize,
    last_handles_back: bool,
    root_sentinel_armed: bool,
    root_slot_dirty: bool,
    pending_self_go: Option<PendingSelfGo>,
    pending_target_stack: Option<PendingTargetStack>,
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
    /// explicit `session_id`, whose page had no entry of its own.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_session_id(strategy: WebUrlStrategy, session_id: u64) -> Self {
        Self::with_initial_entry(strategy, session_id, HistoryEntryKind::External)
    }

    /// Create a multi-entry history tracker reading the browser's pre-existing
    /// `history.state` entry so reloading a multi-entry page adopts its
    /// existing session and slot instead of pushing duplicate root entries. A
    /// page reloaded on its sentinel uses that one again, or goes back to the
    /// entry below it before it writes a stack.
    #[must_use]
    pub(crate) fn with_initial_entry(
        strategy: WebUrlStrategy,
        session_id: u64,
        initial_entry: HistoryEntryKind,
    ) -> Self {
        let initial = sanitize_session_id(session_id);
        let single = if initial_entry == HistoryEntryKind::Sentinel {
            SingleEntryHistory::on_sentinel()
        } else {
            SingleEntryHistory::new()
        };
        let initial_reload_entry = match initial_entry {
            HistoryEntryKind::Multi {
                session,
                index,
                path,
            } if session != 0 => Some((sanitize_session_id(session), index, path)),
            _ => None,
        };
        let highest = initial_reload_entry
            .as_ref()
            .map_or(initial, |(s, _, _)| initial.max(*s));
        let mint_floor = if highest >= MAX_JS_SAFE_SESSION.saturating_sub(1024) {
            0
        } else {
            highest
        };
        let mut seen_foreign_sessions = VecDeque::new();
        if let Some((reload_sid, _, _)) = &initial_reload_entry {
            seen_foreign_sessions.push_back(*reload_sid);
        }
        Self {
            session_id: initial,
            session_mint: IdMint::<NonZeroU64>::starting_after(mint_floor)
                .ending_at(MAX_JS_SAFE_SESSION),
            traverse_mint: IdMint::new(),
            seen_foreign_sessions,
            initial_reload_entry,
            strategy,
            single,
            pending_multi_seed: None,
            pending_single_handoff: None,
            active_multi: false,
            entries: Vec::new(),
            last_stack: Vec::new(),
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

    fn record_foreign_session(&mut self, session: u64) {
        if session == 0 || self.seen_foreign_sessions.contains(&session) {
            return;
        }
        if self.seen_foreign_sessions.len() >= MAX_SEEN_FOREIGN_SESSIONS {
            let _ = self.seen_foreign_sessions.pop_front();
        }
        self.seen_foreign_sessions.push_back(session);
    }

    fn advance_session_id(&mut self) {
        loop {
            let minted = if let Ok(id) = self.session_mint.next() {
                id.get()
            } else {
                self.session_mint = IdMint::<NonZeroU64>::new().ending_at(MAX_JS_SAFE_SESSION);
                self.session_mint
                    .next()
                    .expect("BUG: fresh 53-bit session mint issues its first ID")
                    .get()
            };
            if minted != self.session_id && !self.seen_foreign_sessions.contains(&minted) {
                self.session_id = minted;
                return;
            }
        }
    }

    fn mint_go_ticket(&self) -> NonZeroU64 {
        self.traverse_mint
            .next()
            .expect("BUG: browser history traversal ticket mint is not exhausted")
    }

    /// Ticket of the currently in-flight programmatic `HistoryCommand::Go`,
    /// used to correlate asynchronous `navigation.traverseTo` rejections.
    #[cfg_attr(
        not(any(test, target_arch = "wasm32")),
        expect(
            dead_code,
            reason = "called by wasm32 `WebSystemNavigation` and unit tests"
        )
    )]
    #[must_use]
    pub(crate) fn pending_go_ticket(&self) -> Option<NonZeroU64> {
        self.pending_self_go.map(|p| p.ticket)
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

    #[cfg_attr(
        not(any(test, target_arch = "wasm32")),
        expect(
            dead_code,
            reason = "called by wasm32 `WebSystemNavigation` and unit tests"
        )
    )]
    pub(crate) fn mark_pending_go_uses_navigation_api(&mut self, ticket: NonZeroU64) {
        if let Some(pending) = &mut self.pending_self_go
            && pending.ticket == ticket
        {
            pending.via_navigation_api = true;
        }
    }

    fn arm_self_go(&mut self, target_cursor: usize, delta: i32) {
        let ticket = self.mint_go_ticket();
        self.pending_self_go = Some(PendingSelfGo {
            ticket,
            session: self.session_id,
            target_cursor,
            delta,
            via_navigation_api: false,
        });
    }

    fn reset_multi_for_single(&mut self) {
        self.active_multi = false;
        self.entries.clear();
        self.last_stack.clear();
        self.cursor = 0;
        self.root_sentinel_armed = false;
        self.root_slot_dirty = false;
        self.pending_self_go = None;
        self.pending_target_stack = None;
        self.pending_single_handoff = None;
        self.awaiting_answer = None;
        self.advance_session_id();
        self.single = SingleEntryHistory::new();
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
            self.entries.truncate(1);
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
            self.initial_reload_entry = None;
            self.pending_multi_seed = None;
            self.last_stack.clear();
            let formatted = location.map(|loc| self.strategy.format_url(loc));
            if self.active_multi {
                if self.pending_self_go.is_some() {
                    self.pending_target_stack = None;
                    self.awaiting_answer = None;
                    self.pending_single_handoff = Some((handles_back, formatted));
                    return Vec::new();
                }
                let browser_slot = self.cursor + usize::from(self.root_sentinel_armed);
                if let Some(delta) = Self::checked_delta(browser_slot, 0) {
                    self.pending_target_stack = None;
                    self.awaiting_answer = None;
                    self.pending_single_handoff = Some((handles_back, formatted));
                    self.root_sentinel_armed = false;
                    self.arm_self_go(0, delta);
                    return vec![HistoryCommand::Go(delta)];
                }
                self.reset_multi_for_single();
            }
            return self.single.set_state(handles_back, formatted.as_deref());
        }

        let prior_stack = std::mem::replace(&mut self.last_stack, stack.to_vec());
        self.pending_single_handoff = None;

        if !self.active_multi {
            if self.single.is_retreating() {
                self.initial_reload_entry = None;
                self.pending_multi_seed = Some((handles_back, stack.to_vec()));
                return Vec::new();
            }
            if self.single.is_armed() {
                self.initial_reload_entry = None;
                let commands = self.single.set_state(false, None);
                self.pending_multi_seed = Some((handles_back, stack.to_vec()));
                return commands;
            }
            self.single = SingleEntryHistory::new();
            self.active_multi = true;
            if let Some((reload_session, reload_index, reload_path)) =
                self.initial_reload_entry.take()
                && reload_index.checked_add(1) == Some(stack.len())
                && stack.last().is_some_and(|top| *top == reload_path)
            {
                self.session_id = reload_session;
                self.entries = stack.to_vec();
                self.cursor = reload_index;
                self.root_sentinel_armed = false;
                self.root_slot_dirty = false;
                let top_url = self.strategy.format_url(&stack[reload_index]);
                let mut commands = vec![HistoryCommand::ReplaceMulti {
                    session: self.session_id,
                    index: reload_index,
                    path: stack[reload_index].clone(),
                    url: top_url.clone(),
                }];
                if stack.len() == 1 && handles_back {
                    self.entries.truncate(1);
                    self.root_sentinel_armed = true;
                    commands.push(HistoryCommand::PushSentinel { url: Some(top_url) });
                }
                return commands;
            }
            return self.seed_current_slot(stack, handles_back);
        }

        if self.pending_self_go.is_some() {
            // Remember the full desired stack so a programmatic pop followed by
            // an immediate push reconciles cleanly once `popstate` lands.
            let is_rollback =
                stack == prior_stack.as_slice() && self.entries.get(..stack.len()) == Some(stack);
            self.pending_target_stack = Some(PendingTargetStack {
                stack: stack.to_vec(),
                is_rollback,
            });
            return Vec::new();
        }

        if let Some(pending) = self.awaiting_answer.take() {
            return self.resolve_traversal(pending, &prior_stack, stack, handles_back);
        }

        self.reconcile_app_edit(stack, handles_back)
    }

    fn resolve_traversal(
        &mut self,
        pending: PendingTraversal,
        _prior_stack: &[String],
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
                prior_stack,
                target_cursor,
                landed_path,
            } => {
                // Case 1 (checked FIRST): App vetoed (`PopScope` / `NavigationBlocker`)
                // or refused (`Guard`), keeping the exact stack from before the
                // traversal -> roll browser back to its committed slot in `self.entries`.
                if stack == prior_stack.as_slice() && self.entries.get(..stack.len()) == Some(stack)
                {
                    let dest = stack.len() - 1;
                    if dest != target_cursor {
                        if let Some(delta) = Self::checked_delta(target_cursor, dest) {
                            self.cursor = target_cursor.min(self.entries.len().saturating_sub(1));
                            self.arm_self_go(dest, delta);
                            return vec![HistoryCommand::Go(delta)];
                        }
                        return self.reseed_at_current_slot(stack, handles_back);
                    }
                }

                // Case 2: Target cursor is within our known entries and the app
                // accepted the exact prefix `entries[..=target_cursor]`.
                if target_cursor < self.entries.len() && stack == &self.entries[..=target_cursor] {
                    self.cursor = target_cursor;
                    let mut commands = Vec::new();
                    if (self.cursor == 0 && self.root_slot_dirty)
                        || landed_path != stack[target_cursor]
                    {
                        if self.cursor == 0 {
                            self.root_slot_dirty = false;
                        }
                        commands.push(HistoryCommand::ReplaceMulti {
                            session: self.session_id,
                            index: target_cursor,
                            path: stack[target_cursor].clone(),
                            url: self.strategy.format_url(&stack[target_cursor]),
                        });
                    }
                    if stack.len() == 1 && handles_back && !self.root_sentinel_armed {
                        self.entries.truncate(1);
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
                    if stack.len() > self.cursor + 1
                        && self.entries.get(..stack.len()) == Some(stack)
                        && let Some(delta) = Self::checked_delta(self.cursor, stack.len() - 1)
                    {
                        self.arm_self_go(stack.len() - 1, delta);
                        return vec![HistoryCommand::Go(delta)];
                    }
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
                self.arm_self_go(0, -1);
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
            self.arm_self_go(0, -1);
            self.pending_target_stack = Some(PendingTargetStack {
                stack: stack.to_vec(),
                is_rollback: false,
            });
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
                self.entries.truncate(1);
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
                self.entries.truncate(1);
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
                self.arm_self_go(target_cursor, delta);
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
                self.arm_self_go(target_cursor, delta);
                self.pending_target_stack = Some(PendingTargetStack {
                    stack: stack.to_vec(),
                    is_rollback: false,
                });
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
            self.entries.truncate(1);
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
            if matches_expected {
                self.pending_self_go = None;
                self.cursor = expected.target_cursor;
                if self.pending_single_handoff.is_some() {
                    if let Some(delta) = Self::checked_delta(self.cursor, 0) {
                        self.root_sentinel_armed = false;
                        self.arm_self_go(0, delta);
                        return PopStateOutcome::Commands(vec![HistoryCommand::Go(delta)]);
                    }
                    if let Some((hb, loc)) = self.pending_single_handoff.take() {
                        self.reset_multi_for_single();
                        return PopStateOutcome::Commands(
                            self.single.set_state(hb, loc.as_deref()),
                        );
                    }
                }
                if let Some(PendingTargetStack {
                    stack: target_stack,
                    is_rollback,
                }) = self.pending_target_stack.take()
                {
                    if is_rollback
                        && target_stack.len() > self.cursor + 1
                        && self.entries.get(..target_stack.len()) == Some(target_stack.as_slice())
                        && let Some(delta) =
                            Self::checked_delta(self.cursor, target_stack.len() - 1)
                    {
                        self.arm_self_go(target_stack.len() - 1, delta);
                        return PopStateOutcome::Commands(vec![HistoryCommand::Go(delta)]);
                    }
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
                if self.last_stack.len() == 1
                    && self.cursor == 0
                    && self.last_handles_back
                    && !self.root_sentinel_armed
                {
                    self.entries.truncate(1);
                    self.root_sentinel_armed = true;
                    commands.push(HistoryCommand::PushSentinel {
                        url: Some(self.strategy.format_url(&self.entries[0])),
                    });
                }
                return PopStateOutcome::Commands(commands);
            }

            // On the `window.history.go(delta)` fallback (`!via_navigation_api`),
            // a user Back/Forward `popstate` that fired ahead of our queued
            // `Go(delta)` shifts the browser slot while our relative `Go(delta)`
            // remains queued and will still shift by `expected.delta` next. If
            // `index + expected.delta` lands inside `0..self.entries.len()`, keep
            // `pending_self_go` armed at that shifted slot so no second `Go`
            // stacks on top of the in-flight one.
            if !expected.via_navigation_api
                && let HistoryEntryKind::Multi {
                    session,
                    index,
                    path,
                } = &kind
                && *session == expected.session
                && let Some(new_target) = i128::try_from(*index)
                    .ok()
                    .and_then(|idx| idx.checked_add(i128::from(expected.delta)))
                    .and_then(|s| usize::try_from(s).ok())
                    .filter(|&t| t < self.entries.len())
            {
                let from_cursor = self.cursor;
                if *index < self.entries.len() {
                    self.cursor = *index;
                }
                self.pending_self_go = Some(PendingSelfGo {
                    target_cursor: new_target,
                    ..expected
                });
                if self.pending_single_handoff.is_some() {
                    return PopStateOutcome::Commands(Vec::new());
                }
                if self.pending_target_stack.is_none() && !self.last_stack.is_empty() {
                    let is_rollback = self.entries.get(..self.last_stack.len())
                        == Some(self.last_stack.as_slice());
                    self.pending_target_stack = Some(PendingTargetStack {
                        stack: self.last_stack.clone(),
                        is_rollback,
                    });
                }
                return if index.checked_add(1) == Some(from_cursor) {
                    PopStateOutcome::RequestBack
                } else {
                    PopStateOutcome::NavigateTo { path: path.clone() }
                };
            }

            self.pending_self_go = None;
            // A different history event arrived while `Go(delta)` was in flight.
            if self.pending_single_handoff.is_some() {
                if let HistoryEntryKind::Multi { session, index, .. } = &kind
                    && *session == self.session_id
                    && *index > 0
                    && let Some(delta) = Self::checked_delta(*index, 0)
                {
                    self.cursor = (*index).min(self.entries.len().saturating_sub(1));
                    self.arm_self_go(0, delta);
                    return PopStateOutcome::Commands(vec![HistoryCommand::Go(delta)]);
                }
                if let Some((hb, loc)) = self.pending_single_handoff.take() {
                    if let HistoryEntryKind::Multi { session, .. } = &kind
                        && *session != self.session_id
                    {
                        self.record_foreign_session(*session);
                    }
                    self.reset_multi_for_single();
                    return PopStateOutcome::Commands(self.single.set_state(hb, loc.as_deref()));
                }
            }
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
                self.cursor = 0;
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
                    self.record_foreign_session(session);
                    self.awaiting_answer = Some(PendingTraversal::ForeignSession);
                    return PopStateOutcome::NavigateTo { path };
                }
                if index == self.cursor {
                    return PopStateOutcome::Commands(Vec::new());
                }
                let from_cursor = self.cursor;
                if index < self.entries.len() {
                    self.cursor = index;
                }
                self.awaiting_answer = Some(PendingTraversal::SameSession {
                    prior_stack: self.last_stack.clone(),
                    target_cursor: index,
                    landed_path: path.clone(),
                });
                if index.checked_add(1) == Some(from_cursor) {
                    PopStateOutcome::RequestBack
                } else {
                    PopStateOutcome::NavigateTo { path }
                }
            }
            HistoryEntryKind::Sentinel => {
                self.awaiting_answer = None;
                if self.last_stack.len() == 1
                    && self.entries.len() == 1
                    && self.cursor == 0
                    && self.last_handles_back
                {
                    self.root_sentinel_armed = true;
                    PopStateOutcome::Commands(vec![HistoryCommand::ReplaceSentinel {
                        url: Some(self.strategy.format_url(&self.entries[0])),
                    }])
                } else {
                    let dest = self.cursor;
                    self.arm_self_go(dest, -1);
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
    /// promise for `ticket` so `pending_self_go` never wedges future history
    /// updates, while ignoring stale rejections from superseded traversals.
    #[cfg_attr(
        not(any(test, target_arch = "wasm32")),
        expect(
            dead_code,
            reason = "called by wasm32 `WebSystemNavigation` and unit tests"
        )
    )]
    pub(crate) fn on_traverse_rejected(&mut self, ticket: NonZeroU64) -> Vec<HistoryCommand> {
        if self.retired || self.pending_self_go.is_none_or(|p| p.ticket != ticket) {
            return Vec::new();
        }
        self.pending_self_go = None;
        if let Some((hb, loc)) = self.pending_single_handoff.take() {
            self.reset_multi_for_single();
            return self.single.set_state(hb, loc.as_deref());
        }
        let desired = self
            .pending_target_stack
            .take()
            .map_or_else(|| self.last_stack.clone(), |p| p.stack);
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
        self.pending_single_handoff = None;
        self.root_sentinel_armed = false;
        self.single.retire();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::num::NonZeroU64;

    use flui_platform::MAX_OPENED_URL_LEN;

    use super::{
        HistoryCommand, HistoryEntryKind, MultiEntryHistory, PopStateOutcome, SingleEntryHistory,
        WebUrlStrategy,
    };
    use crate::owner::web_url::{
        extract_bounded_href_before_hash, history_url, parse_base_href,
        rewrite_bounded_initial_address,
    };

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
        // Vetoed -> emits `Go(+1)` targeting cursor 2 (dispatched via `navigation.traverseTo`).
        assert_eq!(
            h.set_state(true, Some("/b"), &s(&["/", "/a", "/b"])),
            vec![HistoryCommand::Go(1)]
        );
        let first_ticket = h.pending_go_ticket().expect("in-flight Go(1) ticket");
        h.mark_pending_go_uses_navigation_api(first_ticket);
        // User clicks Back again from slot 1 to index 0 before `Go(+1)` lands:
        // browser moved 1 slot Back (1 -> 0), so it must NOT be swallowed!
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::RequestBack
        );
        // Vetoed again -> rolls back `Go(+2)` to cursor 2!
        assert_eq!(
            h.set_state(true, Some("/b"), &s(&["/", "/a", "/b"])),
            vec![HistoryCommand::Go(2)]
        );
        let active_ticket = h.pending_go_ticket().expect("in-flight Go(2) ticket");
        // A stale rejection from an earlier superseded traversal must be ignored.
        let stale_ticket = NonZeroU64::new(active_ticket.get().saturating_add(999)).unwrap();
        assert_eq!(
            h.on_traverse_rejected(stale_ticket),
            Vec::<HistoryCommand>::new()
        );
        assert_eq!(h.pending_go_ticket(), Some(active_ticket));

        // 2. Matching `navigation.traverseTo` rejection clears `pending_self_go` and re-seeds cleanly.
        let rejected_fixup = h.on_traverse_rejected(active_ticket);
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

        // 2. Unmounting `Router` at slot 1 (`["/", "/feed"]`) retreats `Go(-1)` to slot 0
        // first so no dead `Multi` slot remains stranded below `Base`, then hands off to `SingleEntryHistory`.
        assert_eq!(h.set_state(true, None, &[]), vec![HistoryCommand::Go(-1)]);
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![
                HistoryCommand::ReplaceBase { url: None },
                HistoryCommand::PushSentinel { url: None },
            ])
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

        // Percent-encoding of spaces and non-ASCII characters in `<base href>` without
        // double-encoding pre-encoded `%XX` segments, plus case-insensitive `%XX` stripping.
        assert_eq!(parse_base_href("/my app/", origin), "/my%20app");
        assert_eq!(parse_base_href("/my%20app/", origin), "/my%20app");
        assert_eq!(parse_base_href("/états/", origin), "/%C3%A9tats");
        let space_base = WebUrlStrategy::from_base_href(Some("/my app/"), origin);
        assert_eq!(
            space_base.rewrite_initial_href("https://example.com/my%20app/note/1"),
            "https://example.com/note/1"
        );
        let lower_pct_base = WebUrlStrategy::from_base_href(Some("/%c3%a9tats/"), origin);
        assert_eq!(
            lower_pct_base.rewrite_initial_href("https://example.com/%C3%A9tats/note/1"),
            "https://example.com/note/1"
        );

        // Pre-hash URL extraction succeeds when `#hash` pushes raw `location.href` past
        // `MAX_OPENED_URL_LEN`, and returns `None` only when the pre-`#` base itself exceeds the bound.
        let long_hash_prefix = format!(
            "https://app.example.com/index.html#/search?q={}",
            "a".repeat(MAX_OPENED_URL_LEN)
        );
        let sliced_err = Err(long_hash_prefix[..=MAX_OPENED_URL_LEN].to_owned());
        assert_eq!(
            extract_bounded_href_before_hash(sliced_err),
            Some("https://app.example.com/index.html".into())
        );
        assert_eq!(
            extract_bounded_href_before_hash(Err("a".repeat(MAX_OPENED_URL_LEN + 1))),
            None
        );

        // Cold-start bounded rewrite under `Hash` and `<base href>` subpaths accepts routes
        // whose rewritten length fits `MAX_OPENED_URL_LEN` even when raw `location.href` exceeds it,
        // while keeping genuinely oversized routes oversized.
        let valid_hash = format!("#/search?q={}", "a".repeat(8_150));
        let rewritten_hash = rewrite_bounded_initial_address(
            &WebUrlStrategy::Hash,
            Some("https://app.example.com"),
            Some(Ok(valid_hash)),
            None,
        )
        .expect("rewritten hash address");
        assert!(rewritten_hash.len() <= MAX_OPENED_URL_LEN);
        assert!(rewritten_hash.starts_with("https://app.example.com/search?q="));

        let oversized_hash = format!("#/search?q={}", "a".repeat(MAX_OPENED_URL_LEN));
        let rejected_hash = rewrite_bounded_initial_address(
            &WebUrlStrategy::Hash,
            Some("https://app.example.com"),
            Some(Err(oversized_hash[..=MAX_OPENED_URL_LEN].to_owned())),
            None,
        )
        .expect("oversized hash prefix");
        assert!(rejected_hash.len() > MAX_OPENED_URL_LEN);
    }

    #[test]
    fn multi_entry_root_dirty_disarm_retreat_handoff_sentinel_popstate_and_non_colliding_sessions()
    {
        // 1. Retreating `SingleEntryHistory` defers seeding `MultiEntryHistory` until `Back` lands.
        let mut handoff = MultiEntryHistory::new(WebUrlStrategy::default());
        assert_eq!(handoff.set_state(false, Some("/"), &[]), vec![base("/")]);
        assert_eq!(handoff.set_state(true, Some("/"), &[]), vec![sentinel("/")]);
        assert_eq!(
            handoff.set_state(false, Some("/"), &[]),
            vec![HistoryCommand::Back]
        );
        // `single` is now retreating: mounting a `Router` defers until `on_popstate` completes the retreat.
        assert_eq!(
            handoff.set_state(true, Some("/feed"), &s(&["/", "/feed"])),
            Vec::<HistoryCommand>::new()
        );
        let h_sid = handoff.session_id();
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::Commands(vec![
                HistoryCommand::ReplaceMulti {
                    session: h_sid,
                    index: 0,
                    path: "/".into(),
                    url: "/".into(),
                },
                HistoryCommand::PushMulti {
                    session: h_sid,
                    index: 1,
                    path: "/feed".into(),
                    url: "/feed".into(),
                },
            ])
        );

        // 2. Programmatic pop from `["/", "/feed"]` back to `["/"]` with `handles_back = true`
        // arms the root sentinel on arrival at slot 0, handles `Sentinel` popstate in `active_multi`,
        // flushes `root_slot_dirty` on disarm and growth, and disarms cleanly via `Go(-1)`.
        assert_eq!(
            handoff.set_state(true, Some("/"), &s(&["/"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Multi {
                session: h_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::PushSentinel {
                url: Some("/".into()),
            }])
        );
        // Duplicate `Sentinel` popstate while `root_sentinel_armed` is true is a no-op;
        // Back to slot 0 followed by Forward back onto `Sentinel` re-arms `root_sentinel_armed`
        // with `ReplaceSentinel`.
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Sentinel),
            PopStateOutcome::Commands(Vec::new())
        );
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Multi {
                session: h_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Sentinel),
            PopStateOutcome::Commands(vec![HistoryCommand::ReplaceSentinel {
                url: Some("/".into()),
            }])
        );
        // Updating root query while `root_sentinel_armed == true` updates sentinel and marks slot 0 dirty.
        assert_eq!(
            handoff.set_state(true, Some("/?q=1"), &s(&["/?q=1"])),
            vec![HistoryCommand::ReplaceSentinel {
                url: Some("/?q=1".into()),
            }]
        );
        // Growing to 2 entries while `root_slot_dirty == true` retreats `Go(-1)` to slot 0 first
        // so slot 0 is rewritten to `"/?q=1"` before pushing `"/item"`.
        assert_eq!(
            handoff.set_state(true, Some("/item"), &s(&["/?q=1", "/item"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Multi {
                session: h_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![
                HistoryCommand::ReplaceMulti {
                    session: h_sid,
                    index: 0,
                    path: "/?q=1".into(),
                    url: "/?q=1".into(),
                },
                HistoryCommand::PushMulti {
                    session: h_sid,
                    index: 1,
                    path: "/item".into(),
                    url: "/item".into(),
                },
            ])
        );
        // Stale `Sentinel` popstate when stack has 2 entries retreats `Go(-1)`.
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Sentinel),
            PopStateOutcome::Commands(vec![HistoryCommand::Go(-1)])
        );
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Multi {
                session: h_sid,
                index: 1,
                path: "/item".into(),
            }),
            PopStateOutcome::Commands(Vec::new())
        );

        // Return to 1-entry root with `handles_back = true`, dirty slot 0, then disarm (`handles_back = false`):
        // `Go(-1)` retreats off sentinel and flushes `ReplaceMulti(0, "/?q=2")` on arrival at slot 0.
        assert_eq!(
            handoff.set_state(true, Some("/?q=1"), &s(&["/?q=1"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Multi {
                session: h_sid,
                index: 0,
                path: "/?q=1".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::PushSentinel {
                url: Some("/?q=1".into()),
            }])
        );
        assert_eq!(
            handoff.set_state(true, Some("/?q=2"), &s(&["/?q=2"])),
            vec![HistoryCommand::ReplaceSentinel {
                url: Some("/?q=2".into()),
            }]
        );
        assert_eq!(
            handoff.set_state(false, Some("/?q=2"), &s(&["/?q=2"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            handoff.on_popstate(HistoryEntryKind::Multi {
                session: h_sid,
                index: 0,
                path: "/?q=1".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::ReplaceMulti {
                session: h_sid,
                index: 0,
                path: "/?q=2".into(),
                url: "/?q=2".into(),
            }])
        );

        // 3. Racing user Browser Back during in-flight `Go(-2)` uses the true browser slot (`2`)
        // to classify slot 1 as `RequestBack` rather than Forward `NavigateTo("/a")`.
        let mut race = MultiEntryHistory::new(WebUrlStrategy::default());
        let r_sid = race.session_id();
        let _ = race.set_state(true, Some("/b"), &s(&["/", "/a", "/b"]));
        assert_eq!(
            race.set_state(false, Some("/dashboard"), &s(&["/dashboard"])),
            vec![HistoryCommand::Go(-2)]
        );
        assert_eq!(
            race.on_popstate(HistoryEntryKind::Multi {
                session: r_sid,
                index: 1,
                path: "/a".into(),
            }),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            race.set_state(false, Some("/dashboard"), &s(&["/dashboard"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            race.on_popstate(HistoryEntryKind::Multi {
                session: r_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::ReplaceMulti {
                session: r_sid,
                index: 0,
                path: "/dashboard".into(),
                url: "/dashboard".into(),
            }])
        );

        // 4. Session rotation via `IdMint` skips observed foreign session `S + 1` so subsequent
        // Back onto `{ session: S + 1, index: 0 }` is never dropped as `SameSession` at cursor 0.
        let mut foreign = MultiEntryHistory::with_session_id(WebUrlStrategy::default(), 100);
        let _ = foreign.set_state(false, Some("/login"), &s(&["/login"]));
        assert_eq!(
            foreign.on_popstate(HistoryEntryKind::Multi {
                session: 101,
                index: 2,
                path: "/secret".into(),
            }),
            PopStateOutcome::NavigateTo {
                path: "/secret".into(),
            }
        );
        let _ = foreign.set_state(false, Some("/login"), &s(&["/login"]));
        assert_ne!(foreign.session_id(), 100);
        assert_ne!(
            foreign.session_id(),
            101,
            "rotated session ID must skip observed foreign session 101"
        );
        assert_eq!(
            foreign.on_popstate(HistoryEntryKind::Multi {
                session: 101,
                index: 0,
                path: "/old-root".into(),
            }),
            PopStateOutcome::NavigateTo {
                path: "/old-root".into(),
            }
        );
    }

    /// A tab whose page can be reloaded: what it holds, and where it stands.
    struct Tab {
        entries: Vec<HistoryEntryKind>,
        at: usize,
    }

    impl Tab {
        /// Do as `page` asks, and tell it of each entry it goes back to.
        fn apply(&mut self, page: &mut MultiEntryHistory, commands: Vec<HistoryCommand>) {
            let mut commands = VecDeque::from(commands);
            while let Some(command) = commands.pop_front() {
                let multi = |session, index, path| HistoryEntryKind::Multi {
                    session,
                    index,
                    path,
                };
                let (entry, is_new) = match command {
                    HistoryCommand::ReplaceBase { .. } => (HistoryEntryKind::Base, false),
                    HistoryCommand::ReplaceSentinel { .. } => (HistoryEntryKind::Sentinel, false),
                    HistoryCommand::PushSentinel { .. } => (HistoryEntryKind::Sentinel, true),
                    HistoryCommand::ReplaceMulti {
                        session,
                        index,
                        path,
                        ..
                    } => (multi(session, index, path), false),
                    HistoryCommand::PushMulti {
                        session,
                        index,
                        path,
                        ..
                    } => (multi(session, index, path), true),
                    HistoryCommand::Back | HistoryCommand::Go(-1) => {
                        let PopStateOutcome::Commands(more) = self.back(page) else {
                            panic!("the page is asked about its own step back");
                        };
                        commands.extend(more);
                        continue;
                    }
                    HistoryCommand::Go(delta) => panic!("no page here goes {delta}"),
                };
                if is_new {
                    self.at += 1;
                    self.entries.truncate(self.at);
                    self.entries.push(entry);
                } else {
                    self.entries[self.at] = entry;
                }
            }
        }

        fn back(&mut self, page: &mut MultiEntryHistory) -> PopStateOutcome {
            self.at = self.at.checked_sub(1).expect("the site was left");
            page.on_popstate(self.entries[self.at].clone())
        }
    }

    /// A page that handles Back at its root stands on the sentinel, with a
    /// `Router` and without one. Reloaded there it keeps to its two entries, and
    /// one Back is still asked of it.
    #[test]
    fn a_page_reloaded_on_its_sentinel_adds_no_entry() {
        let routed = s(&["/"]);
        let grown = s(&["/", "/note"]);
        for stack in [&[], routed.as_slice()] {
            let mut tab = Tab {
                entries: vec![HistoryEntryKind::External],
                at: 0,
            };
            let open = |tab: &mut Tab, handles_back, stack: &[String]| {
                let here = tab.entries[tab.at].clone();
                let mut page =
                    MultiEntryHistory::with_initial_entry(WebUrlStrategy::default(), 11, here);
                let commands = page.set_state(handles_back, Some("/"), stack);
                tab.apply(&mut page, commands);
                page
            };
            for load in 0..4 {
                let mut page = open(&mut tab, true, stack);
                assert_eq!(
                    (tab.entries.len(), tab.at),
                    (2, 1),
                    "{stack:?}, load {load}"
                );
                assert_eq!(tab.entries[1], HistoryEntryKind::Sentinel);
                if load == 3 {
                    assert_eq!(tab.back(&mut page), PopStateOutcome::RequestBack);
                    let commands = page.set_state(true, Some("/"), stack);
                    tab.apply(&mut page, commands);
                    assert_eq!((tab.entries.len(), tab.at), (2, 1), "Back was handled");
                }
            }
            let _page = open(&mut tab, false, stack);
            assert_eq!(tab.at, 0, "{stack:?}: Back is no longer handled");

            let _page = open(&mut tab, true, stack);
            let _page = open(&mut tab, false, &grown);
            assert_eq!(
                (tab.entries.len(), tab.at),
                (2, 1),
                "{stack:?}, then a note"
            );
            let below = &tab.entries[0];
            assert!(
                matches!(below, HistoryEntryKind::Multi { index: 0, path, .. } if path == "/"),
                "{below:?}"
            );
        }
    }

    #[test]
    fn reload_adopts_matching_history_state_unmount_waits_for_in_flight_go_and_fallback_go_never_underflows()
     {
        // 1. Canonical IPv6 host comparison in `parse_base_href`.
        assert_eq!(
            parse_base_href("https://[0:0:0:0:0:0:0:1]/app/", Some("https://[::1]")),
            "/app"
        );
        assert_eq!(
            parse_base_href("//[0:0:0:0:0:0:0:1]:8443/app/", Some("https://[::1]:8443")),
            "/app"
        );

        // 2. Page reload on `["/", "/note"]` adopts the browser's existing `multi` state
        // (`index: 1, path: "/note"`) without pushing duplicate `"/"` entries across reloads.
        let mut browser_entries: Vec<HistoryEntryKind> = vec![HistoryEntryKind::External];
        let mut browser_idx: usize = 0;
        let apply_to_model = |cmds: &[HistoryCommand],
                              entries: &mut Vec<HistoryEntryKind>,
                              idx: &mut usize| {
            for cmd in cmds {
                match cmd {
                    HistoryCommand::ReplaceBase { .. } => entries[*idx] = HistoryEntryKind::Base,
                    HistoryCommand::ReplaceSentinel { .. } => {
                        entries[*idx] = HistoryEntryKind::Sentinel;
                    }
                    HistoryCommand::PushSentinel { .. } => {
                        entries.truncate(*idx + 1);
                        entries.push(HistoryEntryKind::Sentinel);
                        *idx += 1;
                    }
                    HistoryCommand::ReplaceMulti {
                        session,
                        index,
                        path,
                        ..
                    } => {
                        entries[*idx] = HistoryEntryKind::Multi {
                            session: *session,
                            index: *index,
                            path: path.clone(),
                        };
                    }
                    HistoryCommand::PushMulti {
                        session,
                        index,
                        path,
                        ..
                    } => {
                        entries.truncate(*idx + 1);
                        entries.push(HistoryEntryKind::Multi {
                            session: *session,
                            index: *index,
                            path: path.clone(),
                        });
                        *idx += 1;
                    }
                    HistoryCommand::Back => {
                        *idx = idx.checked_sub(1).expect("browser underflow on Back");
                    }
                    HistoryCommand::Go(delta) => {
                        let next = (*idx as isize) + (*delta as isize);
                        assert!(
                            next >= 0 && (next as usize) < entries.len(),
                            "browser history out-of-bounds Go({delta}) from {idx} (len {})",
                            entries.len()
                        );
                        *idx = next as usize;
                    }
                }
            }
        };

        let mut initial = MultiEntryHistory::with_session_id(WebUrlStrategy::default(), 42);
        let seed_cmds = initial.set_state(false, Some("/note"), &s(&["/", "/note"]));
        apply_to_model(&seed_cmds, &mut browser_entries, &mut browser_idx);
        assert_eq!(browser_entries.len(), 2);
        assert_eq!(browser_idx, 1);

        for reload_num in 0..4 {
            let mut reloaded = MultiEntryHistory::with_initial_entry(
                WebUrlStrategy::default(),
                1000 + reload_num,
                browser_entries[browser_idx].clone(),
            );
            let reload_cmds = reloaded.set_state(false, Some("/note"), &s(&["/", "/note"]));
            apply_to_model(&reload_cmds, &mut browser_entries, &mut browser_idx);
            assert_eq!(
                browser_entries.len(),
                2,
                "reload #{reload_num} must reuse existing history slots without growing browser history"
            );
            assert_eq!(browser_idx, 1);
            assert_eq!(reloaded.session_id(), 42);
        }

        // 3a. Unmounting `Router` (`stack.is_empty()`) while `Go(-1)` (`2 -> 1`) is in flight
        // waits for `Go(-1)` to land before retreating `1 -> 0`, never stacking `Go(-1) + Go(-2)`.
        let mut unmount_a = MultiEntryHistory::new(WebUrlStrategy::default());
        let ua_sid = unmount_a.session_id();
        let _ = unmount_a.set_state(false, Some("/b"), &s(&["/", "/a", "/b"]));
        assert_eq!(
            unmount_a.set_state(false, Some("/a"), &s(&["/", "/a"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            unmount_a.set_state(false, None, &[]),
            Vec::<HistoryCommand>::new(),
            "unmount during in-flight Go(-1) must not emit a stacked Go(-2)"
        );
        assert_eq!(
            unmount_a.on_popstate(HistoryEntryKind::Multi {
                session: ua_sid,
                index: 1,
                path: "/a".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::Go(-1)])
        );
        assert_eq!(
            unmount_a.on_popstate(HistoryEntryKind::Multi {
                session: ua_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::ReplaceBase { url: None }])
        );

        // 3b. Unmounting `Router` while veto `Go(+1)` (`0 -> 1`) is in flight does not hand off
        // prematurely to `SingleEntryHistory` at slot 0 while `Go(+1)` is still flying.
        let mut unmount_b = MultiEntryHistory::new(WebUrlStrategy::default());
        let ub_sid = unmount_b.session_id();
        let _ = unmount_b.set_state(true, Some("/a"), &s(&["/", "/a"]));
        assert_eq!(
            unmount_b.on_popstate(HistoryEntryKind::Multi {
                session: ub_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            unmount_b.set_state(true, Some("/a"), &s(&["/", "/a"])),
            vec![HistoryCommand::Go(1)]
        );
        assert_eq!(
            unmount_b.set_state(true, None, &[]),
            Vec::<HistoryCommand>::new(),
            "unmount during in-flight Go(+1) must wait for Go(+1) before handing off"
        );
        assert_eq!(
            unmount_b.on_popstate(HistoryEntryKind::Multi {
                session: ub_sid,
                index: 1,
                path: "/a".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::Go(-1)])
        );
        assert_eq!(
            unmount_b.on_popstate(HistoryEntryKind::Multi {
                session: ub_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![
                HistoryCommand::ReplaceBase { url: None },
                HistoryCommand::PushSentinel { url: None },
            ])
        );

        // 4. Non-Navigation-API `history.go(delta)` fallback: user Forward `popstate(2)`
        // arriving ahead of in-flight `Go(-1)` keeps `pending_self_go` armed at `2 + (-1) = 1`
        // so subsequent `set_state` never stacks `Go(-2)` to index `-1`.
        let mut fallback = MultiEntryHistory::new(WebUrlStrategy::default());
        let fb_sid = fallback.session_id();
        let _ = fallback.set_state(false, Some("/b"), &s(&["/c", "/b", "/b"]));
        assert_eq!(
            fallback.on_popstate(HistoryEntryKind::Multi {
                session: fb_sid,
                index: 1,
                path: "/b".into(),
            }),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            fallback.set_state(false, Some("/b"), &s(&["/c", "/b"])),
            Vec::<HistoryCommand>::new()
        );
        // User clicks Forward (`1 -> 2` queued in browser); before `popstate(2)` arrives,
        // app sets stack `["/c"]`, emitting `Go(-1)`.
        assert_eq!(
            fallback.set_state(false, Some("/c"), &s(&["/c"])),
            vec![HistoryCommand::Go(-1)]
        );
        // Browser fires `popstate(2)` first (`Go(-1)` is still queued behind it -> will land at 1).
        assert_eq!(
            fallback.on_popstate(HistoryEntryKind::Multi {
                session: fb_sid,
                index: 2,
                path: "/b".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/b".into() }
        );
        // Even if app refuses `/b` and keeps `["/c"]`, no second `Go` is emitted while `Go(-1)` flies.
        assert_eq!(
            fallback.set_state(false, Some("/c"), &s(&["/c"])),
            Vec::<HistoryCommand>::new()
        );
        // Now the in-flight `Go(-1)` lands at `2 - 1 = 1` and reconciles `1 -> 0` via `Go(-1)`.
        assert_eq!(
            fallback.on_popstate(HistoryEntryKind::Multi {
                session: fb_sid,
                index: 1,
                path: "/b".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::Go(-1)])
        );
        assert_eq!(
            fallback.on_popstate(HistoryEntryKind::Multi {
                session: fb_sid,
                index: 0,
                path: "/c".into(),
            }),
            PopStateOutcome::Commands(Vec::new())
        );

        // 5. When `window.navigation.traverseTo` handled the traversal (`via_navigation_api`),
        // a raced user Forward `popstate(2)` supersedes `traverseTo` immediately instead of
        // predicting a relative `history.go(delta)` shift.
        let mut nav_api = MultiEntryHistory::new(WebUrlStrategy::default());
        let na_sid = nav_api.session_id();
        let _ = nav_api.set_state(false, Some("/b"), &s(&["/c", "/b", "/b"]));
        let _ = nav_api.on_popstate(HistoryEntryKind::Multi {
            session: na_sid,
            index: 1,
            path: "/b".into(),
        });
        let _ = nav_api.set_state(false, Some("/b"), &s(&["/c", "/b"]));
        assert_eq!(
            nav_api.set_state(false, Some("/c"), &s(&["/c"])),
            vec![HistoryCommand::Go(-1)]
        );
        let ticket = nav_api.pending_go_ticket().expect("pending go ticket");
        nav_api.mark_pending_go_uses_navigation_api(ticket);
        assert_eq!(
            nav_api.on_popstate(HistoryEntryKind::Multi {
                session: na_sid,
                index: 2,
                path: "/b".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/b".into() }
        );
        assert_eq!(nav_api.pending_go_ticket(), None);

        // 6. Conversely, on the `history.go` fallback (`via_navigation_api == false`), rapid
        // double-Back + double-veto must NOT stack `Go(+1) + Go(+2) = +3` past `entries.len() - 1`:
        // it waits for `Go(+1)` (`0 -> 1`) to land and then emits `Go(+1)` (`1 -> 2`).
        let mut fallback_veto = MultiEntryHistory::new(WebUrlStrategy::default());
        let fv_sid = fallback_veto.session_id();
        let _ = fallback_veto.set_state(true, Some("/b"), &s(&["/", "/a", "/b"]));
        let _ = fallback_veto.on_popstate(HistoryEntryKind::Multi {
            session: fv_sid,
            index: 1,
            path: "/a".into(),
        });
        assert_eq!(
            fallback_veto.set_state(true, Some("/b"), &s(&["/", "/a", "/b"])),
            vec![HistoryCommand::Go(1)]
        );
        assert_eq!(
            fallback_veto.on_popstate(HistoryEntryKind::Multi {
                session: fv_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            fallback_veto.set_state(true, Some("/b"), &s(&["/", "/a", "/b"])),
            Vec::<HistoryCommand>::new(),
            "fallback history.go must wait for in-flight Go(+1) instead of stacking Go(+2)"
        );
        assert_eq!(
            fallback_veto.on_popstate(HistoryEntryKind::Multi {
                session: fv_sid,
                index: 1,
                path: "/a".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::Go(1)])
        );
        assert_eq!(
            fallback_veto.on_popstate(HistoryEntryKind::Multi {
                session: fv_sid,
                index: 2,
                path: "/b".into(),
            }),
            PopStateOutcome::Commands(Vec::new())
        );
    }
}
