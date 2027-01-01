# ADR-0548: Routable supports redirects, catch-all segments, root truncation, in-place query updates, and navigation blockers

- **Status:** Implemented (2026-12-28)
- **Date:** 2026-12-28
- **Supersedes:** [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) §1 where it forbade variant attributes beyond `#[route("...")]`, multi-segment parameters, or non-prefix `back_stack` rules, and §2 where `RouterHandle::go` replaced kept pages whose `#[query]` fields changed; [ADR-0443](ADR-0443-a-nested-router-is-a-run-of-one-typed-stack-a-guard-decides-an-edit-before-it-commits-and-a-pops-result-is-typed-by-its-route.md) §2 where shell themes did not reach `Outlet` popups, and §5 where only `Router::guard` refused forward edits and only `PopScope` refused pops
- **Related:** [ADR-0546](ADR-0546-web-history-tracks-the-router-stack-with-multi-entry-navigation-and-falls-back-to-a-single-sentinel.md) (browser history replaces the current entry on in-place query updates), [ADR-0547](ADR-0547-predictive-back-drives-the-active-transition-route-animation-from-platform-gesture-progress.md) (predictive back consults active `NavigationBlocker` predicates before scrubbing), [ADR-0086](ADR-0086-signal-writes-through-event-context.md) (`on_blocked` and `on_refused` receive `&mut EventContext<'_>`), [ADR-0496](ADR-0496-an-act-answers-with-the-application-code-that-ran-for-it-and-a-mark-is-a-line-a-developer-adds.md) (`RouteLink` attributes activations to its creation site under `R`)

## Context and problem statement

ADR-0330 and ADR-0443 gave FLUI one typed `Router<R>` over a `#[derive(Routable)]` enum, nested `Outlet` runs, `Router::guard`, and `PopScope<T>`. Five recurring application needs remained unhandled or required lossy workarounds:

1. Multi-segment paths (`/files/:..segments`), declarative URL aliases (`#[redirect("/legacy/:id")]`), and stack-root routes (`#[route("/onboarding", root)]`, which should not synthesize `/` underneath them in `back_stack`) were rejected by `#[derive(Routable)]`.
2. Updating `#[query]` parameters via `RouterHandle::go("/search?q=beta")` failed `PartialEq` against `Search { q: "alpha" }`, unmounting the page, losing local widget state (scroll offset, text focus), and running a full page transition.
3. Unsaved-form blocking (`PopScope`) intercepted only `pop`, leaving `RouterHandle::{push, replace, go}`, `RouteLink`, and browser Forward / history jumps unguarded at the component level, while `Router::guard` lived only at the root `Router` without access to descendant form state.
4. String-based links risked open-redirect bugs (`Dioxus#4134`), and adaptive two-pane list-detail layouts had no reactive projection over the flat `Vec<R>` stack.
5. Opening a dialog or popup from inside a local `Theme` / `CupertinoTheme` override (or an `Outlet` shell's theme) lost that override because the popup mounted on the outer navigator's `Overlay`.

Scope: `flui-macros` (`#[derive(Routable)]`), `flui-widgets` (`Routable`, `__derive`, `Router`, `RouterHandle::watch`, `RouteLink`, `NavigationBlocker`, `BlockedNavigation`, `AdaptiveRouterScene`, `InheritedTheme`, `CapturedThemes`, `InheritedThemeCapture`, `PageHandle`), `flui-material` (`Theme`, `show_dialog`), and `flui-cupertino` (`CupertinoTheme`).

How should FLUI extend `Routable`, `Router`, and `PageHandle` to support these five capabilities while keeping a single typed stack owner and zero runtime string-table overhead?

## Decision drivers

- Compile-time verification: route aliases, catch-all parameters, and `root` attributes are checked by `#[derive(Routable)]` with exact spans; links accept only concrete `R: Routable` values.
- State preservation on query updates: changing `#[query]` fields updates the existing page in place without remounting or running an entrance transition.
- Multi-instance, unmount-safe blocking: N concurrent `NavigationBlocker<R>` widgets can mount anywhere under an outer or nested `Router<R>`, ignore covered and hidden (`HiddenScope`) subtrees, stay active across open pageless popups, and clean up automatically on unmount.
- Signal-writing callbacks and trail attribution: `NavigationBlocker::on_blocked` and `RouteLink::on_refused` pass `&mut EventContext<'_>` (ADR-0086), and `RouteLink<R>` records its creation site under `R` in the development-agent trail (ADR-0496).
- Live root themes, captured local overrides: `CapturedThemes::boundary` at the popup-hosting navigator boundary keeps root themes above the navigator live while replaying local and shell overrides around popups.

## Considered options

1. Keep ADR-0330 / ADR-0443 unchanged and require manual `Routable` implementations, root-level guard state hoisting, and manual theme wrapping inside every dialog builder.
2. Extend `#[derive(Routable)]` with `#[redirect]`, trailing `:..name` catch-all `Vec<T>` fields, `root`, and hidden page-identity helpers; update `__same_page` query changes in place in `RouterHandle::go`; add `RouteLink<R>`, multi-instance `NavigationBlocker<R>`, `RouterHandle::watch`, `AdaptiveRouterScene<R>`, and `CapturedThemes` / `InheritedThemeCapture`.
3. Introduce a second untyped string router or a separate query-state store alongside `Router<R>`.

## Decision

Chosen option: 2, because every route remains a value of `R` in the single flat stack while eliminating remounts on query changes, manual dialog theme plumbing, and hoisted form-dirty globals.

### §1. `#[derive(Routable)]` redirects, catch-all segments, roots, and `back_stack`

- **Trailing catch-all (`:..name`).** A `#[route]` pattern may end with one `:..name` segment bound to a `Vec<T>` field (`T: FromStr + Display`), matching zero or more trailing path segments. Catch-all patterns rank below fixed-length patterns in `from_path` specificity, and `to_path` rejects segments containing `/` by encoding each element individually.
- **Declarative aliases (`#[redirect("...")]`).** A `#[route]` variant may carry zero or more `#[redirect("/old/:id")]` attributes whose parameters match the variant's path parameters (and cannot collide with any `#[route]` or other `#[redirect]` shape). `from_path` parses a redirect pattern directly into the target variant, while `to_path` always prints the canonical `#[route]` pattern.
- **Stack roots (`#[route("...", root)]`).** Marking a variant `root` sets hidden `Routable::__is_root_route(&self) -> bool` (forwarded through `#[nest]` via `__derive::child_is_root`). In `Routable::back_stack`:
  - If the full parsed route is `root`, `back_stack` returns `vec![full]` immediately.
  - When the type (or a nested child) declares `#[redirect]` (`__back_stack_canonical() == true`, forwarded via `__derive::child_back_stack_canonical`), `back_stack` walks prefixes of `full.to_path()` rather than the alias path.
  - Prefix walking skips intermediate catch-all matches (`__is_catch_all()`, forwarded via `__derive::child_is_catch_all`), deduplicates adjacent or final `__same_page` matches (`__derive::child_same_page`), and clears earlier prefixes whenever an intermediate prefix is `root`.
  - `NestedValue::is_root` for parked `branches` restoration remains `self.to_path() == RoutePath::root()` (ADR-0443 §4), so deep links or queries into a branch whose variant carries `root` are never discarded for a stale parked stack.

### §2. In-place `#[query]` updates, `RouterHandle::watch`, `RouteLink`, and `AdaptiveRouterScene`

- **Page identity (`__same_page`).** `#[derive(Routable)]` generates `Routable::__same_page(&self, other: &Self) -> bool`, comparing the variant discriminant, path parameter fields, and nested child `__same_page` while ignoring `#[query]` fields.
- **In-place `go`.** In `RouterHandle::go` (and `NavigationOp::Go`), entries above the exact `PartialEq` prefix that match `__same_page` (verified by `EntryKey` across user `PartialEq` calls) update their route value and increment their `revision` in place, rebuilding the outer navigator and every enclosing shell `Outlet` navigator without remounting pages or running transitions. When entries are also added or removed in the same `go`, the updated `(route, revision)` entries commit atomically inside `apply` after `prepare` and `require_current` succeed.
- **Reactive watch and scenes.** `RouterHandle::watch(&self, ctx: &dyn BuildContext)` subscribes `ctx` to a synchronous `Signal<u64>` tracked against its own `(EntryKey, revision)` baseline (`signal_told`), independent of async `RouterHandle::listen` task delivery. `RouteLink<R>` (`LinkMode::{Push, Replace, Go}`, `on_refused(&mut EventContext<'_>, &RouterError) -> O`, `RouteLink::is_active`) and `AdaptiveRouterScene<R>` (`SceneStrategy`, `SinglePaneStrategy`, `ListDetailStrategy`, `pane_flex`) build on `Router::<R>::of` and `watch`, keeping `AdaptiveRouterScene` rendered whenever its page is the active page (including behind translucent `PopupRoute` dialogs).

### §3. Multi-instance `NavigationBlocker<R>`

- Any number of `NavigationBlocker<R>` widgets may mount under an outer or nested `Router<R>` (`StackCore::register_blocker`). Each tracks its enclosing `PageHandle` and `HiddenScope` state (committing state updates before dropping replaced handles) and unregisters on `dispose`.
- Before `push`, `replace`, `go` (when the target changes the stack), `pop`, `PageHandle::{pop, maybe_pop, dismiss}`, System Back, or a back gesture commits, `RouterShared` snapshots active blockers (`!hidden`, on the active page ignoring covering `PopupRoute`s, or within the target `RouteId` on a covered `PageHandle::dismiss`) and evaluates `when` / `when_fn(&BlockedNavigation<'_>) -> BlockerDecision` outside all borrows under `FirstPanic` containment (failing closed if a predicate panics, even during an unwind).
- `RouterHandle::recheck` asks no blocker, where the guard then redirects the Router included, and `PageHandle::dismiss` or a back swipe of a last page takes nothing and asks none. A covered shell that is dismissed asks its own blockers and those of the page it shows, not those of the pages under that one (`a_rechecks_redirect_asks_no_blocker`, `the_blocker_of_the_last_page_hears_of_no_edit`, `the_blocker_of_a_slots_only_page_hears_of_no_dismissal`).
- `BlockedNavigation<'a>` exposes `from()` (the location the edit leaves: the one on top, or that of the covered page a dismissal takes off), `to()` (always in the outer `Router`'s full path space, including edits made through a nested `RouterHandle<C>`), and `cause()` (`BlockerCause::{Push, Replace, Go, Pop}`). When blocked, every blocking widget's `on_blocked(&mut EventContext<'_>, &BlockedNavigation<'_>) -> O` runs outside borrows, forward edits return `Err(RouterError::Blocked)`, `maybe_pop_with` returns `MaybePopped::Refused` preserving the caller's value (and any callback panic), and gesture `Started` checks evaluate predicates without firing `on_blocked` prematurely.

### §4. `CapturedThemes` and popup handles

- `InheritedTheme`, `CapturedThemes`, and `InheritedThemeCapture` live in `flui_widgets::navigator`. `Navigator` places `CapturedThemes::boundary` only when it hosts its own popups, so themes mounted above the popup-hosting navigator stay live through normal inheritance while local themes (including themes wrapped around an `Outlet` shell page) are captured by `PageHandle::of(ctx)` and replayed around popups pushed via `PageHandle::{push_popup, push_popup_with_handle}`.
- `PageHandle::{dismiss, dismiss_with}` removes its specific route even when covered, routing `PageStack`-owned pages through `PageStack::dismiss` so `Router::guard` locking, per-route `NavigationBlocker` checks, and `push_for_result` completer delivery all hold.

### Consequences

- Good, because query-driven filtering, sorting, and search update in place with zero state loss and replace the current browser history entry cleanly.
- Good, because unsaved-changes blockers compose locally inside forms at any nesting depth without global singletons or missed navigation doors.
- Good, because Material and Cupertino dialogs inherit local and shell theme overrides automatically while still reacting live to root dark/light theme switches.
- Neutral, because `BlockedNavigation` borrows `&RoutePath` rather than `&R` so blockers registered at nested `#[nest]` levels and outer levels share one erased registration table on `RouterShared`.

### Confirmation

- Derive and compile-fail suites: `crates/flui-widgets/tests/routable_derive.rs` and `crates/flui-widgets/tests/routable_ui.rs` (`catchall_and_root_invalid`, `redirect_invalid`).
- Widget scenario tests: `navigation_blocker.rs`, `route_link.rs`, `route_patterns.rs`, `router_popups.rs` and `router_scene.rs` of `crates/flui-widgets/tests`, `crates/flui-material/tests/show_dialog.rs`, and `crates/flui-cupertino/tests/theme.rs`.

## Pros and cons of the options

### 1. Manual `Routable` impls, root-only guards, and manual dialog themes

- Good, because it adds no new surface to `flui-macros` or `flui-widgets`.
- Bad, because every query update destroys page state, form blockers miss `push`/`go`/links, and dialogs lose shell themes.

### 2. Integrated `Routable` extensions, in-place query `go`, `NavigationBlocker<R>`, and `CapturedThemes`

- Good, because all five capabilities share the single typed `Router<R>` stack with compile-time path and link checking.
- Bad, because `Routable` gains four `#[doc(hidden)]` derive hooks (`__is_root_route`, `__same_page`, `__back_stack_canonical`, `__is_catch_all`).

### 3. Separate string router or external query store

- Bad, because splitting URL state across two owners recreates the state-desynchronization bugs ADR-0330 eliminated.

