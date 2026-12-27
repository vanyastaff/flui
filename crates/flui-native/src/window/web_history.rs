//! Browser history state machines and URL strategy codecs for Web navigation
//! (ADR-0330 §5, ADR-0546). The DOM half is `window::web::history`.
//!
//! - [`MultiEntryHistory`] mirrors a `Router`'s active flat stack into
//!   multi-entry browser history (`__flui_entry: "multi"`), enabling browser
//!   Back, Forward, history-list jumps, `PopScope` veto rollback, and
//!   `Router::guard` refusal rollback.
//! - When `stack` is empty (a home app without a `Router`, or a vacant
//!   `Router`), [`MultiEntryHistory`] delegates to [`SingleEntryHistory`],
//!   keeping at most one sentinel entry above the base entry while
//!   `handles_back` holds.
//! - [`WebUrlStrategy`] formats and parses route paths for both `<base href>`
//!   subpaths (`Path { base_path }`, guarding segment boundaries) and static
//!   hash routing (`Hash`, `#/path`).

#![forbid(unsafe_code)]

/// How route paths map to browser URLs on the web (ADR-0546).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WebUrlStrategy {
    /// Path-based URLs mounted under `base_path` (normalized: `""` for root or
    /// `"/subpath"` without a trailing slash).
    Path { base_path: String },
    /// Hash-based URLs (`#/note/1`), for static hosts without SPA rewrites.
    Hash,
}

impl Default for WebUrlStrategy {
    fn default() -> Self {
        Self::Path {
            base_path: String::new(),
        }
    }
}

impl WebUrlStrategy {
    /// Path strategy derived from a `<base href="...">` attribute value.
    #[must_use]
    pub(crate) fn from_base_href(href: Option<&str>) -> Self {
        Self::Path {
            base_path: href.map_or_default(parse_base_href),
        }
    }

    /// Format a FLUI route path (starting with `/`) as a browser URL string.
    #[must_use]
    pub(crate) fn format_url(&self, route_path: &str) -> String {
        let encoded = history_url(route_path);
        match self {
            Self::Path { base_path } => {
                if base_path.is_empty() {
                    encoded
                } else if encoded == "/" {
                    format!("{base_path}/")
                } else {
                    format!("{base_path}{encoded}")
                }
            }
            Self::Hash => format!("#{encoded}"),
        }
    }

    /// Parse a browser location (`pathname`, `search`, `hash`) back into a FLUI
    /// route path (starting with `/`).
    #[cfg_attr(
        not(any(test, target_arch = "wasm32")),
        expect(
            dead_code,
            reason = "used by the wasm32 web cold-start loader and native unit tests"
        )
    )]
    #[must_use]
    pub(crate) fn parse_location(&self, pathname: &str, search: &str, hash: &str) -> String {
        match self {
            Self::Hash => {
                let raw = hash.strip_prefix('#').unwrap_or(hash);
                // Only hashes starting with `/` address a route; plain document
                // anchors (`#section`) or empty hashes open `/`. Strip any
                // trailing secondary `#fragment` so `RoutePath::parse` accepts it.
                let route = raw.split('#').next().unwrap_or(raw);
                if route.starts_with('/') {
                    route.to_owned()
                } else {
                    "/".to_owned()
                }
            }
            Self::Path { base_path } => {
                let stripped = strip_base_path(pathname, base_path);
                let normalized = if stripped.is_empty() { "/" } else { stripped };
                if search.is_empty() {
                    normalized.to_owned()
                } else if search.starts_with('?') {
                    format!("{normalized}{search}")
                } else {
                    format!("{normalized}?{search}")
                }
            }
        }
    }
}

/// Normalize a `<base href="...">` string (absolute URL, protocol-relative URL,
/// or relative path) into a single-leading-slash subpath without trailing slash
/// (`""` for root).
#[must_use]
pub(crate) fn parse_base_href(href: &str) -> String {
    let trimmed = href.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Strip query and fragment BEFORE locating the authority's trailing `/` so
    // `https://example.com?a=/b` yields `""` rather than `"/b"`.
    let before_qf = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let path_only = if let Some(after_scheme) = before_qf
        .split_once("://")
        .map(|(_, rest)| rest)
        .or_else(|| before_qf.strip_prefix("//"))
    {
        match after_scheme.find('/') {
            Some(slash) => &after_scheme[slash..],
            None => "/",
        }
    } else {
        before_qf
    };
    // Collapse leading slashes and relative `./` prefixes so
    // `<base href="./">`, `<base href="./app/">`, and
    // `https://example.com//app/` normalize cleanly without producing `/.` or
    // protocol-relative `//app`.
    let mut normalized = path_only.trim_start_matches('/');
    while let Some(rest) = normalized.strip_prefix("./") {
        normalized = rest.trim_start_matches('/');
    }
    let trimmed_slash = normalized.trim_end_matches('/');
    if trimmed_slash.is_empty() || trimmed_slash == "." {
        String::new()
    } else {
        format!("/{trimmed_slash}")
    }
}

/// Strip `base_path` from `pathname` only on a segment boundary (`Dioxus#1564`),
/// so base `"/app"` strips `"/app"` and `"/app/note/1"` but leaves
/// `"/application"` intact.
fn strip_base_path<'a>(pathname: &'a str, base_path: &str) -> &'a str {
    if base_path.is_empty() {
        return pathname;
    }
    let Some(rest) = pathname.strip_prefix(base_path) else {
        return pathname;
    };
    if rest.is_empty() || rest.starts_with('/') {
        rest
    } else {
        pathname
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct PendingTraversal {
    from_cursor: usize,
    target_cursor: usize,
}

/// Maximum exact unsigned integer representable in a JS `Number` (`2^53 - 1`).
const MAX_JS_SAFE_SESSION: u64 = (1u64 << 53) - 1;

/// Multi-entry browser history state machine (ADR-0546) with automatic
/// fallback to [`SingleEntryHistory`] when no flat `Router` stack is reported.
static NEXT_MULTI_SESSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Normalize an external session ID into a non-zero JS-safe 53-bit integer.
const fn sanitize_session_id(raw: u64) -> u64 {
    let masked = raw & MAX_JS_SAFE_SESSION;
    if masked == 0 { 1 } else { masked }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MultiEntryHistory {
    session_id: u64,
    strategy: WebUrlStrategy,
    single: SingleEntryHistory,
    active_multi: bool,
    entries: Vec<String>,
    cursor: usize,
    pending_self_go: bool,
    pending_target_stack: Option<Vec<String>>,
    awaiting_answer: Option<PendingTraversal>,
    retired: bool,
}

impl MultiEntryHistory {
    /// Create a multi-entry history tracker formatted by `strategy` with a
    /// monotonically increasing process-local session ID.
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
            active_multi: false,
            entries: Vec::new(),
            cursor: 0,
            pending_self_go: false,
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
        if !self.active_multi && stack.is_empty() {
            let formatted = location.map(|loc| self.strategy.format_url(loc));
            return self.single.set_state(handles_back, formatted.as_deref());
        }
        if stack.is_empty() {
            // Router became vacant or unmounted after multi-entry use.
            self.awaiting_answer = None;
            return Vec::new();
        }

        if !self.active_multi {
            self.active_multi = true;
            self.entries = stack.to_vec();
            self.cursor = stack.len() - 1;
            let mut commands = Vec::with_capacity(stack.len());
            commands.push(HistoryCommand::ReplaceMulti {
                session: self.session_id,
                index: 0,
                path: stack[0].clone(),
                url: self.strategy.format_url(&stack[0]),
            });
            for (idx, path) in stack.iter().enumerate().skip(1) {
                commands.push(HistoryCommand::PushMulti {
                    session: self.session_id,
                    index: idx,
                    path: path.clone(),
                    url: self.strategy.format_url(path),
                });
            }
            return commands;
        }

        if self.pending_self_go {
            // Remember the full desired stack so a programmatic pop followed by
            // an immediate push reconciles cleanly once `popstate` lands.
            self.pending_target_stack = Some(stack.to_vec());
            return Vec::new();
        }

        if let Some(pending) = self.awaiting_answer.take() {
            return self.resolve_traversal(pending, stack);
        }

        self.reconcile_app_edit(stack)
    }

    fn resolve_traversal(
        &mut self,
        pending: PendingTraversal,
        stack: &[String],
    ) -> Vec<HistoryCommand> {
        let from_prefix = self.entries.get(..=pending.from_cursor).unwrap_or(&[]);

        // Case 1 (checked FIRST): App vetoed (`PopScope`) or refused (`Guard`),
        // keeping the exact stack from before the traversal -> roll browser back
        // to `from_cursor`. Checking this before target-path equality ensures
        // duplicate consecutive URLs (e.g. `["/a", "/a"]`) still roll back on veto.
        if stack == from_prefix && pending.target_cursor != pending.from_cursor {
            if let Some(delta) = Self::checked_delta(pending.target_cursor, pending.from_cursor) {
                self.cursor = pending
                    .from_cursor
                    .min(self.entries.len().saturating_sub(1));
                self.pending_self_go = true;
                return vec![HistoryCommand::Go(delta)];
            }
            return Vec::new();
        }

        // Case 2: Target cursor is within our known entries and the app accepted
        // the traversal (stack length and top match the landed entry).
        if pending.target_cursor < self.entries.len()
            && stack.len() == pending.target_cursor + 1
            && stack.last().map(String::as_str)
                == self.entries.get(pending.target_cursor).map(String::as_str)
        {
            self.cursor = pending.target_cursor;
            return Vec::new();
        }

        // Case 3: Guard redirected the traversal, or browser landed on an entry
        // within `self.entries` whose depth/content differs from `stack`.
        // Land `self.cursor` at the browser's actual slot and reconcile the
        // router's stack uniformly (retreating, replacing, or pushing as needed)
        // so `self.entries` stays aligned with browser history.
        if pending.target_cursor < self.entries.len() {
            self.cursor = pending.target_cursor;
            return self.reconcile_app_edit(stack);
        }

        // Target cursor exceeded `self.entries.len()`: re-seed cleanly from `stack`
        // under a fresh session ID so `self.cursor < self.entries.len()` always holds.
        self.advance_session_id();
        self.entries = stack.to_vec();
        self.cursor = self.entries.len() - 1;
        let top = &self.entries[self.cursor];
        vec![HistoryCommand::ReplaceMulti {
            session: self.session_id,
            index: self.cursor,
            path: top.clone(),
            url: self.strategy.format_url(top),
        }]
    }

    fn reconcile_app_edit(&mut self, stack: &[String]) -> Vec<HistoryCommand> {
        debug_assert!(
            self.cursor < self.entries.len(),
            "BUG: MultiEntryHistory cursor must stay in bounds"
        );
        let current_slice = &self.entries[..=self.cursor];
        if stack == current_slice {
            return Vec::new();
        }

        // Pure push(es) above current cursor.
        if stack.len() > self.cursor + 1 && &stack[..=self.cursor] == current_slice {
            self.entries.truncate(self.cursor + 1);
            let mut commands = Vec::with_capacity(stack.len() - self.cursor - 1);
            for path in &stack[self.cursor + 1..] {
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

        // In-place replace or query update at same depth.
        if stack.len() == self.cursor + 1 && stack[..self.cursor] == self.entries[..self.cursor] {
            let top = stack[self.cursor].clone();
            self.entries[self.cursor].clone_from(&top);
            return vec![HistoryCommand::ReplaceMulti {
                session: self.session_id,
                index: self.cursor,
                path: top.clone(),
                url: self.strategy.format_url(&top),
            }];
        }

        // Programmatic pop(s) matching a strict prefix of our history: use
        // `history.go(-delta)` so the browser's Forward stack stays intact!
        if stack.len() <= self.cursor && stack == &self.entries[..stack.len()] {
            let target_cursor = stack.len() - 1;
            if let Some(delta) = Self::checked_delta(self.cursor, target_cursor) {
                self.cursor = target_cursor;
                self.pending_self_go = true;
                return vec![HistoryCommand::Go(delta)];
            }
            return Vec::new();
        }

        // General divergence (e.g. `go("/other")` or `replace_all(Login)`):
        // retreat if the stack shrank, replace at same depth, or push when deeper.
        // Leave `self.entries` mirroring the actual browser slots until `Go(delta)`
        // lands so any edits arriving in flight still emit `ReplaceMulti` for the
        // landed slot when `on_popstate` reconciles `pending_target_stack`.
        let target_len = stack.len();
        if target_len < self.cursor + 1 {
            let target_cursor = target_len - 1;
            if let Some(delta) = Self::checked_delta(self.cursor, target_cursor) {
                self.cursor = target_cursor;
                self.pending_self_go = true;
                self.pending_target_stack = Some(stack.to_vec());
                return vec![HistoryCommand::Go(delta)];
            }
            return Vec::new();
        }

        // Same or greater depth with divergence: update current entry and push tail.
        self.entries.truncate(self.cursor + 1);
        let mut commands = Vec::new();
        let at_cur = stack[self.cursor].clone();
        if self.entries[self.cursor] != at_cur {
            self.entries[self.cursor].clone_from(&at_cur);
            commands.push(HistoryCommand::ReplaceMulti {
                session: self.session_id,
                index: self.cursor,
                path: at_cur.clone(),
                url: self.strategy.format_url(&at_cur),
            });
        }
        for path in &stack[self.cursor + 1..] {
            self.cursor += 1;
            self.entries.push(path.clone());
            commands.push(HistoryCommand::PushMulti {
                session: self.session_id,
                index: self.cursor,
                path: path.clone(),
                url: self.strategy.format_url(path),
            });
        }
        commands
    }

    /// Handle a browser `popstate` traversal landing on `kind`.
    pub(crate) fn on_popstate(&mut self, kind: HistoryEntryKind) -> PopStateOutcome {
        if self.retired {
            return PopStateOutcome::Commands(Vec::new());
        }
        if !self.active_multi {
            return self.single.on_popstate(kind);
        }
        if self.pending_self_go {
            self.pending_self_go = false;
            if let Some(target_stack) = self.pending_target_stack.take() {
                // `self.entries` still mirrors the actual browser history slots
                // from before `Go(delta)`, so `reconcile_app_edit` emits
                // `ReplaceMulti` on the landed slot and any `PushMulti` tail
                // that arrived while `Go(delta)` was in flight.
                let commands = self.reconcile_app_edit(&target_stack);
                return PopStateOutcome::Commands(commands);
            }
            return PopStateOutcome::Commands(Vec::new());
        }

        match kind {
            HistoryEntryKind::Multi {
                session,
                index,
                path,
            } => {
                if session != self.session_id {
                    // Entry came from before a hard reload: never compare its
                    // foreign index against `self.cursor`. Ask the router to
                    // navigate to its path without scheduling a cursor delta.
                    self.awaiting_answer = None;
                    return PopStateOutcome::NavigateTo { path };
                }
                if index == self.cursor {
                    return PopStateOutcome::Commands(Vec::new());
                }
                let from_cursor = self.cursor;
                self.awaiting_answer = Some(PendingTraversal {
                    from_cursor,
                    target_cursor: index,
                });
                if index.checked_add(1) == Some(from_cursor) {
                    PopStateOutcome::RequestBack
                } else {
                    PopStateOutcome::NavigateTo { path }
                }
            }
            HistoryEntryKind::External | HistoryEntryKind::Base | HistoryEntryKind::Sentinel => {
                self.awaiting_answer = None;
                PopStateOutcome::Commands(Vec::new())
            }
        }
    }

    /// Stop mutating browser history after the window closes.
    pub(crate) fn retire(&mut self) {
        self.retired = true;
        self.awaiting_answer = None;
        self.pending_self_go = false;
        self.pending_target_stack = None;
        self.single.retire();
    }
}

/// A route path as a history URL: a `.` or `..` segment in the path, which
/// URL parsing would collapse, is percent-encoded so the page keeps the path
/// it showed; any `?query` suffix stays untouched.
pub(crate) fn history_url(path: &str) -> String {
    let (path_part, query) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path, None),
    };
    let mut out = path_part
        .split('/')
        .map(|segment| match segment {
            "." => "%2E",
            ".." => "%2E%2E",
            other => other,
        })
        .collect::<Vec<&str>>()
        .join("/");
    if let Some(query) = query {
        out.push('?');
        out.push_str(query);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{
        HistoryCommand, HistoryEntryKind, MultiEntryHistory, PopStateOutcome, SingleEntryHistory,
        WebUrlStrategy, history_url, parse_base_href,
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

        assert_eq!(
            history.on_popstate(HistoryEntryKind::Base),
            PopStateOutcome::RequestBack
        );
        assert_eq!(
            history.set_state(true, Some("/note/1")),
            vec![base("/note/1"), sentinel("/note/1")]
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
            history.on_popstate(HistoryEntryKind::External),
            PopStateOutcome::Commands(Vec::new())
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

        // 1. Seed `/` -> ReplaceMulti(0).
        assert_eq!(
            h.set_state(false, Some("/"), &s(&["/"])),
            vec![HistoryCommand::ReplaceMulti {
                session: sid,
                index: 0,
                path: "/".into(),
                url: "/".into(),
            }]
        );

        // 2. Push `/note/1` and `/note/2`.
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

        // 3. Browser Back (2 -> 1) -> RequestBack; app pops to `/note/1` -> zero commands (Forward preserved!).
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

        // 4. Browser Forward (1 -> 2) -> NavigateTo("/note/2"); app accepts -> zero commands.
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

        // 5. Browser Back vetoed by `PopScope(can_pop: false)`: stack unchanged -> rolls browser forward `Go(+1)`.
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
        // Self-triggered popstate landing back on 2 is ignored.
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 2,
                path: "/note/2".into(),
            }),
            PopStateOutcome::Commands(Vec::new())
        );

        // 6. Programmatic pop -> `Go(-1)` leaving Forward entry `/note/2` intact.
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

        // 7. In-place query update replaces index 1 without pushing.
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

        // Browser history dropdown jump 3 -> 0 asks NavigateTo("/") (not RequestBack).
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/".into() }
        );
        // Guard refuses -> stack stays at 3 -> rolls browser back `Go(+3)`.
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

        // Once retired, MultiEntryHistory emits no further commands.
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

        // Empty stack falls back cleanly to SingleEntryHistory for non-Router apps.
        let mut home = MultiEntryHistory::new(WebUrlStrategy::default());
        assert_eq!(home.set_state(false, Some("/"), &[]), vec![base("/")]);
        assert_eq!(
            home.set_state(true, Some("/dialog"), &[]),
            vec![sentinel("/dialog")]
        );
    }

    #[test]
    fn multi_entry_hardens_overflow_replace_all_forward_duplicate_veto_and_concurrent_push() {
        // 1. Untrusted `usize::MAX` index must not overflow `index + 1`.
        let mut h = MultiEntryHistory::new(WebUrlStrategy::default());
        let sid = h.session_id();
        let _ = h.set_state(false, Some("/"), &s(&["/"]));
        assert_eq!(
            h.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: usize::MAX,
                path: "/x".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/x".into() }
        );
        // Subsequent set_state must not panic OOB.
        let _ = h.set_state(true, Some("/x"), &s(&["/", "/x"]));
        let _ = h.set_state(true, Some("/y"), &s(&["/", "/x", "/y"]));

        // 2. Foreign session entry (after reload) never collides with index 0.
        let mut s2 = MultiEntryHistory::new(WebUrlStrategy::default());
        let _ = s2.set_state(false, Some("/c"), &s(&["/c"]));
        assert_eq!(
            s2.on_popstate(HistoryEntryKind::Multi {
                session: sid,
                index: 0,
                path: "/old".into(),
            }),
            PopStateOutcome::NavigateTo {
                path: "/old".into()
            }
        );

        // 3. Duplicate consecutive URLs `["/", "/a", "/a"]` still roll back on veto.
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

        // 4. Programmatic pop followed by push before async `popstate` lands
        // pushes `/c` instead of overwriting `/a`.
        let mut race = MultiEntryHistory::new(WebUrlStrategy::default());
        let race_sid = race.session_id();
        let _ = race.set_state(true, Some("/b"), &s(&["/", "/a", "/b"]));
        assert_eq!(
            race.set_state(true, Some("/a"), &s(&["/", "/a"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            race.set_state(true, Some("/c"), &s(&["/", "/a", "/c"])),
            Vec::<HistoryCommand>::new()
        );
        assert_eq!(
            race.on_popstate(HistoryEntryKind::Multi {
                session: race_sid,
                index: 1,
                path: "/a".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::PushMulti {
                session: race_sid,
                index: 2,
                path: "/c".into(),
                url: "/c".into(),
            }])
        );

        // 5. `replace_all` followed by browser Forward to stale index 1 never panics OOB.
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
                path: "/a".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/a".into() }
        );
        let _ = ra.set_state(true, Some("/a"), &s(&["/login", "/a"]));
        let _ = ra.set_state(true, Some("/next"), &s(&["/login", "/a", "/next"]));

        // 6. External session IDs across a hard reload never collide on index 0.
        let mut reload_after = MultiEntryHistory::with_session_id(WebUrlStrategy::default(), 9_001);
        let _ = reload_after.set_state(false, Some("/a"), &s(&["/a"]));
        assert_eq!(
            reload_after.on_popstate(HistoryEntryKind::Multi {
                session: 4_001,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/".into() },
            "entry from prior browser reload must navigate rather than collide on cursor 0"
        );

        // 7. `push` arriving during pending `Go(-delta)` from `replace_all`
        // must still emit `ReplaceMulti` for slot 0 before pushing slot 1.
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

        // 8. Guard redirect during traversal (shorter stack AND deeper stack)
        // reconciles cursor/entries depth uniformly with the router stack.
        let mut guard_short = MultiEntryHistory::new(WebUrlStrategy::default());
        let gs_sid = guard_short.session_id();
        let _ = guard_short.set_state(true, Some("/c"), &s(&["/", "/a", "/b", "/c"]));
        assert_eq!(
            guard_short.on_popstate(HistoryEntryKind::Multi {
                session: gs_sid,
                index: 1,
                path: "/a".into(),
            }),
            PopStateOutcome::NavigateTo { path: "/a".into() }
        );
        // Guard redirects to single-entry `["/login"]`: must retreat from slot 1 to slot 0.
        assert_eq!(
            guard_short.set_state(false, Some("/login"), &s(&["/login"])),
            vec![HistoryCommand::Go(-1)]
        );
        assert_eq!(
            guard_short.on_popstate(HistoryEntryKind::Multi {
                session: gs_sid,
                index: 0,
                path: "/".into(),
            }),
            PopStateOutcome::Commands(vec![HistoryCommand::ReplaceMulti {
                session: gs_sid,
                index: 0,
                path: "/login".into(),
                url: "/login".into(),
            }])
        );
        // Subsequent push must emit PushMulti at index 1 rather than replacing slot 0.
        assert_eq!(
            guard_short.set_state(true, Some("/help"), &s(&["/login", "/help"])),
            vec![HistoryCommand::PushMulti {
                session: gs_sid,
                index: 1,
                path: "/help".into(),
                url: "/help".into(),
            }]
        );

        let mut guard_deep = MultiEntryHistory::new(WebUrlStrategy::default());
        let gd_sid = guard_deep.session_id();
        let _ = guard_deep.set_state(true, Some("/c"), &s(&["/", "/a", "/b", "/c"]));
        let _ = guard_deep.on_popstate(HistoryEntryKind::Multi {
            session: gd_sid,
            index: 1,
            path: "/a".into(),
        });
        assert_eq!(
            guard_deep.set_state(true, Some("/2fa"), &s(&["/", "/login", "/2fa"])),
            vec![
                HistoryCommand::ReplaceMulti {
                    session: gd_sid,
                    index: 1,
                    path: "/login".into(),
                    url: "/login".into(),
                },
                HistoryCommand::PushMulti {
                    session: gd_sid,
                    index: 2,
                    path: "/2fa".into(),
                    url: "/2fa".into(),
                },
            ]
        );
    }

    #[test]
    fn web_url_strategy_base_href_segment_boundary_and_hash_mode() {
        assert_eq!(parse_base_href("/"), "");
        assert_eq!(parse_base_href("./"), "");
        assert_eq!(parse_base_href("."), "");
        assert_eq!(parse_base_href("./app/"), "/app");
        assert_eq!(parse_base_href("/app/"), "/app");
        assert_eq!(parse_base_href("https://example.com/sub/app/"), "/sub/app");
        assert_eq!(parse_base_href("//cdn.example.com/app/"), "/app");
        assert_eq!(parse_base_href("https://example.com//app/"), "/app");
        assert_eq!(parse_base_href("https://example.com?a=/b"), "");
        assert_eq!(parse_base_href("https://example.com#a/b"), "");

        let sub = WebUrlStrategy::from_base_href(Some("https://example.com/app/"));
        assert_eq!(sub.format_url("/"), "/app/");
        assert_eq!(sub.format_url("/note/1?q=rust"), "/app/note/1?q=rust");
        assert_eq!(
            sub.parse_location("/app/note/1", "?q=rust", ""),
            "/note/1?q=rust"
        );
        assert_eq!(sub.parse_location("/app", "", ""), "/");
        // Segment boundary protection (Dioxus#1564): `/application` is NOT stripped by `/app`!
        assert_eq!(sub.parse_location("/application", "", ""), "/application");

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
    }
}
