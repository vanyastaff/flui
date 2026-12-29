# ADR-0546: Web history tracks the Router stack with multi-entry navigation and falls back to a single sentinel

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-27
- **Supersedes:** [ADR-0255](ADR-0255-mobile-and-web-hosts.md) decision 19 where a `Router` publishes a non-empty stack (single-entry sentinel remains for apps without a `Router`)
- **Related:** [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (the typed `Router` and `UrlOwner` seam), [ADR-0443](ADR-0443-a-nested-router-is-a-run-of-one-typed-stack-a-guard-decides-an-edit-before-it-commits-and-a-pops-result-is-typed-by-its-route.md) (deferred multi-entry web history to its own record, option S2), [ADR-0254](ADR-0254-window-contract.md) §4 (`WindowHandler` requires every method with no default body)

## Context and problem statement

ADR-0330 §5 and ADR-0443 kept the web backend on a single-entry sentinel in `window.history` (`SingleEntryHistory` in `crates/flui-native/src/window/web_history.rs`). That keeps browser Back working as a system Back, but leaves three gaps on the web:

1. Browser Forward never works and the browser's Back/Forward dropdown shows at most one entry.
2. Applications hosted under a subpath (`<base href="/app/">`) or on static hosts without SPA rewrites (hash URLs `#/path`) have no URL strategy layer (`Dioxus#1564`, `flutter#107996`).
3. Browser-initiated Forward or multi-step history jumps have no path back into `WindowHandler` and `UiRuntime` to apply `NavigationOp::Go` and notify `RouterHandle` listeners (`Dioxus#1657`).

Scope: `flui-view` (`UrlOwner`, `UrlOwnerSlot`), `flui-platform` (`SystemNavigationState`, `WindowHandler`), `flui-runtime` (`SystemNavigationCoalescer`, `UiRuntime::handle_system_location`), `flui-app` (`RuntimeEvent::SystemLocation`), `flui-native` (`owner::web_url`, `owner::web`, `window::web_history`, `window::web::history`, `WindowDelivery`), and `flui-widgets` (`RouterUrlOwner`).

How should FLUI track a `Router`'s stack in browser history while keeping single-entry sentinel compatibility for home apps without a `Router`, respecting `PopScope` vetoes and `Router::guard` refusals, and avoiding browser scroll-restoration regressions?

## Decision drivers

- One stack owner: `Router` remains the sole owner of navigation state; the web adapter reconciles browser history to the stack reported in `SystemNavigationState`.
- Synchronous frame path: `PopScope` and `Router::guard` remain synchronous; browser history reconciliation runs as pure state-machine commands outside borrows.
- Backwards compatibility: a home app without a `Router` (`SystemNavigationState::stack` empty) keeps the existing single-entry sentinel behavior so popups and root `PopScope`s still intercept Back.
- Web standards in 2026: prefer `window.navigation.traverseTo` (Baseline 2026 across Chrome/Edge 102+, Safari 26.2+, Firefox 147+) for programmatic delta traversals when present, falling back to `window.history.go(delta)` where absent.
- Respect browser scroll restoration: never unconditionally overwrite `history.scrollRestoration = 'manual'` (`TanStack#7956`).
- Host-testable core: the full multi-entry state machine and URL strategy live in `#![forbid(unsafe_code)]` pure Rust tested on native hosts alongside wasm32 tests.

## Considered options

1. Keep the single-entry sentinel forever.
2. Mirror the `Router`'s flat stack paths into multi-entry browser history (`MultiEntryHistory`) with `WebUrlStrategy` (`Path { base_path }` and `Hash`), `WindowHandler::location_requested` for Forward and jumps, `window.navigation.traverseTo` feature-detection with `window.history` fallback, and single-entry fallback when `stack` is empty.
3. Move stack ownership into `window.history.state` and serialize `Routable` values into the browser.

## Decision

Chosen option: 2, because it delivers real browser Back, Forward, history-list jumps, subpath `<base href>` support, and hash routing without introducing a second stack owner or requiring `Routable` serialization.

### §1. Stack publication and incoming location requests

- `UrlOwner::stack(&self) -> Option<Rc<[RoutePath]>>` (default: `None`, keeping apps without a `Router` on the single-entry sentinel path) publishes the active flat stack paths bottom to top, the last of them the current location. `RouterUrlOwner` overrides it with the full flat stack; `UrlOwnerSlot::stack` forwards it. The runtime asks after every frame, so `RouterUrlOwner` keeps what it answered with the keys and revisions of the entries it is of, and runs a route's `to_path` again only once those differ.
- `SystemNavigationState` gains `pub stack: Vec<String>` (default empty via `SystemNavigationState::new`; populated via `SystemNavigationState::with_stack`). `SystemNavigationCoalescer` sends updates whenever `handles_back` or `stack` changes; `location` is the last of `stack`.
- `WindowHandler::location_requested(&self, location: String)` (required method, no default body, ADR-0254 §4) delivers browser Forward and multi-step history jumps in the window's causal FIFO alongside `back_requested`. `UiRuntime::handle_system_location` bounds `location.len()` to `OpenedUrl::MAX_LEN`, parses the path and applies `NavigationOp::Go`, notifying `RouterHandle` listeners and forcing a fresh `SystemNavigationState` delivery (even if the guard refused) so the web adapter reconciles any refused traversal back to the committed entry.

### §2. Pure-Rust multi-entry state machine and URL strategies

- `MultiEntryHistory` (`crates/flui-native/src/window/web_history.rs`) tracks a monotonic per-session integer `index` and `session_id` stored in history entry state (`{ "__flui_entry": "multi", "__flui_session": S, "__flui_index": N, "__flui_path": "/..." }`) so entries written before a reload never collide with the new session's indices.
- When `state.stack` is empty, `MultiEntryHistory` reconciles cleanly with `SingleEntryHistory` (retreating off any armed single-entry sentinel before seeding multi-entry slots, one an earlier load of the page left included, so a reload adds no entry, and resetting back to `SingleEntryHistory` if a `Router` becomes vacant or unmounts).
- When `state.stack` has a single root entry and `handles_back` is `true` (for example, an open dialog or `PopScope(can_pop: false)` on the root route), `MultiEntryHistory` arms a sentinel above slot 0 so browser Back fires `RequestBack` instead of leaving the site.
- When `state.stack` is non-empty:
  - A push (`stack.len()` grew over a shared prefix) emits `PushMulti { session, index, path, url }`.
  - A replace or in-place query update (`stack.len()` unchanged, top URL changed) emits `ReplaceMulti { session, index, path, url }`.
  - A programmatic pop matching the preceding history entry emits `Go(-delta)` (tracked by a `(session_id, target_cursor)` ticket) so the browser's Forward stack remains intact.
  - A browser traversal with `index + 1 == cursor` asks `PopStateOutcome::RequestBack` (`WindowHandler::back_requested`): if allowed, no push overwrites the Forward stack; if vetoed by `PopScope` or `NavigationBlocker`, `set_state` sees the unchanged stack (checked before path equality so duplicate consecutive URLs still roll back) and emits `Go(+1)` to restore the browser position.
  - A browser traversal with `index > cursor` or `index + 1 < cursor` within the current session asks `PopStateOutcome::NavigateTo { path }` (`WindowHandler::location_requested`): if refused, `set_state` emits `Go(delta)` back to `from_cursor`; if `index >= entries.len()`, or if the entry came from a foreign session ID (before a reload), `set_state` rotates `session_id` and re-seeds all `stack` entries from the current browser slot.
- `WebUrlStrategy` (`crates/flui-native/src/owner/web_url.rs`) supports `Path { base_path }` (parsed from same-origin `<base href>` directories per RFC 3986 §5.2.3, ignoring cross-origin CDN bases, stripping file segments, and matching on segment boundaries so `/app` never strips `/application`) and `Hash` (`#/path`, read from `<meta name="flui-url-strategy" content="hash">`).

### §3. Web DOM adapter

- `WebSystemNavigation` (`crates/flui-native/src/window/web/history.rs`) bounds untrusted JS strings before copying into Wasm linear memory, formats same-origin URLs for `pushState`/`replaceState`, and prefers `window.navigation.traverseTo` for programmatic `Go(delta)` commands when available (recovering via `on_traverse_rejected` if `committed` rejects), falling back to `window.history.go(delta)` where absent.
- On cold start, `WebLoop` (`crates/flui-native/src/owner/web.rs`) reads bounded `location.href` through `owner::web_url::initial_page_address()`, keeping `location.href` verbatim under default root path routing (ADR-0330 §5) and rewriting `<base href>` subpaths or `#/route` hash URLs when active.
- The adapter never mutates `history.scrollRestoration`.

### Consequences

- Good, because browser Back, Forward, and history dropdown entries work naturally for `Router` apps, and `PopScope`, `NavigationBlocker`, and `Router::guard` refusals roll the browser position back consistently.
- Good, because `<base href>` subpath hosting and static-host hash URLs work on cold start and navigation through one pure-Rust URL codec without cross-origin `<base href>` `SecurityError` failures.
- Good, because home apps without a `Router` and 1-entry root `Router` stacks with open popups or `PopScope`s still intercept browser Back.
- Bad, because browser Forward across a hard page reload cannot restore in-memory `Router` state without `Router::restore`; a reload starts a fresh session ID at the current URL.

### Confirmation

- Pure-Rust host tests in `crates/flui-native/src/window/web_history.rs`: `a_reload_on_a_sentinel_adds_no_entry`, `multi_entry_push_back_forward_and_veto_rollback`, `multi_entry_dropdown_jump_and_guard_refusal_rollback`, `multi_entry_foreign_session_and_out_of_bounds_reseed_all_slots_with_rotated_session`, `multi_entry_ticketed_self_go_traverse_rejection_and_guard_redirects`, `multi_entry_reconciles_single_to_multi_and_multi_to_single_and_root_sentinel`, `web_url_strategy_base_href_origin_file_segments_and_cold_start_rewrite`, and `single_entry_history_guards_popstate_and_releases_at_root`.
- Runtime and widget integration tests in `crates/flui-widgets/tests/url_owner.rs`: `system_location_request_applies_go_notifies_listeners_and_resyncs_on_guard_refusal`.
- Wasm32 probes in `crates/flui-native/tests/wasm32/page_address.rs` and `crates/flui-native/tests/wasm32/history_back.rs`.

## Pros and cons of the options

### 1. Single-entry sentinel only

- Good, because it adds no new fields or handler methods.
- Bad, because browser Forward never works and `<base href>` / hash deployment remain broken.

### 2. Multi-entry mirror with `WebUrlStrategy` and single-entry fallback

- Good, because `Router` remains the sole owner of the stack and `Routable` needs no `Serialize`/`Deserialize`.
- Good, because the entire state machine is pure Rust and testable without a browser.
- Bad, because rolling back a vetoed browser Back under `popstate` uses `history.go(+1)` / `navigation.traverseTo` after the traversal event (asynchronous in browsers).

### 3. Browser-owned serialized stack

- Good, because browser state survives hard reloads natively.
- Bad, because every `Routable` would require serialization, untrusted history payloads would bypass `Restore` validation, and two stack owners would diverge.

## More information

- MDN Navigation API (Baseline 2026: Chrome/Edge 102+, Safari 26.2+, Firefox 147+): <https://developer.mozilla.org/en-US/docs/Web/API/Navigation_API>.
- Competitor issues informing invariants: `DioxusLabs/dioxus#1564` (subpath `<base href>`), `DioxusLabs/dioxus#1657` (`popstate` listener notification), `flutter/flutter#107996` (hash vs path URL strategy), `TanStack/router#7956` (avoid unconditional `history.scrollRestoration = 'manual'`).

