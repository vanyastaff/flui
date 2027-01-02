# ADR-0443: A nested router is a run of one typed stack, a guard decides an edit before it commits, and a pop's result is typed by its route

- **Status:** Accepted (2026-12-25)
- **Date:** 2026-12-14
- **Supersedes:** [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) §1's
  "Nesting" bullet, §2's "Dialogs" bullet for a popup opened inside an `Outlet`, §3's `can_pop` in
  a run, typed-result block and Back-key sentence, §4's "only navigator" clause and the guard
  sketched in its "More information";
  [ADR-0262](ADR-0262-persisted-documents-over-a-byte-storage-capability.md) §6's constructor
  `Router::from_stack` only ("Decision" states each clause)
- **Superseded-by:** [ADR-0548](ADR-0548-routable-supports-redirects-catch-all-roots-in-place-queries-and-navigation-blockers.md)
  for §2 where local themes on a shell did not reach popups opened from inside its `Outlet`
  (`CapturedThemes` replays local overrides across the navigator boundary), and §5 where only
  `Router::guard` refused forward edits and only `PopScope` refused pops (`NavigationBlocker<R>`
  guards forward edits and pops from any active page)
- **Superseded-by:** [ADR-0578](ADR-0578-one-shell-is-one-value-of-its-nest-prefix-compared-by-eq.md)
  for what makes two entries one run (§2): their prefix parameters are equal by `==`, where the
  printed prefix was compared, and `Nest::prefix` (§1) is gone
- **Related:** [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (the
  typed Router this extends; the clauses it replaces are named under "Decision"),
  [ADR-0262](ADR-0262-persisted-documents-over-a-byte-storage-capability.md) §6 (the stack an
  application restores; its constructor is named under "Decision"),
  [ADR-0323](ADR-0323-a-value-stays-on-the-owner-thread-unless-its-signature-names-what-crosses.md)
  §1 (a re-entry that finds its owner busy gets a typed outcome),
  [ADR-0546](ADR-0546-web-history-tracks-the-router-stack-with-multi-entry-navigation-and-falls-back-to-a-single-sentinel.md)
  (the browser's history, one entry per page of a Router; it replaces ADR-0255 decision 19 there),
  [ADR-0254](ADR-0254-window-contract.md) §4 (system Back reaches the window's handler),
  [ADR-0025](ADR-0025-local-history-seam.md) (a route that handles a pop internally),
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) and
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (user code
  runs after the commit, the first panic is kept),
  [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (identities come from a mint),
  [ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md) (the runtime names no catalog type),
  [ADR-0074](ADR-0074-realm-scoped-signals.md) §5.2 (`build` drives nothing),
  [ADR-0325](ADR-0325-a-context-is-bound-as-ctx-and-a-description-builder-has-no-with.md) (builder
  names), [ADR-0329](ADR-0329-a-public-enum-is-open-unless-its-closure-is-a-decision.md) (open enums)
- **Sources:** `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7` (tag 3.50.1);
  go_router in `flutter/packages` at `9ec29b6d23e79e8cb83a29ad29311c903d7cd07d` (16.3.0),
  `2fb88d6ce7f2738911bbcf9a0412df3258ad0187` (17.0.1) and
  `ba64ee8b5b9241f264d68464b59d0a82a8e1446f` (18.2.0); the issues and documents listed under
  "More information"

## Context and problem statement

ADR-0330 made navigation one typed `Router<R>` whose stack of `R` values is the location, reached
from the build context. Its gaps entry lists what is not built: `#[nest]` (§1), guards and web
history. One leftover of the closed navigator issue joins them: a `PopScope` hears a pop only as a
`bool`.

| Fact on `main` | Where |
|:--|:--|
| The derive rejects a tuple variant and names `#[nest]` as not built | `crates/flui-macros/src/derive/routable.rs:262` |
| A Router inside a page registers no URL; its stack is local to that page | `url_slot`, `crates/flui-widgets/src/router/router.rs:399` |
| A Router entry's identity is the id of its page on the Router's one navigator | `RouterEntry { id: RouteId, route }`, `router.rs:622`; `RouterObserver::did_pop` forgets by that id, `router.rs:1035` |
| System Back tries every mounted navigator in the reverse order it registered, then the URL owner | `UrlOwnerSlot::pop_back`, `crates/flui-view/src/navigation/url_owner.rs:228`; `NavigatorBackParticipant`, `crates/flui-widgets/src/navigator/navigator.rs:1987` |
| The web keeps one sentinel entry above a base entry, and its `popstate` reaches the window's handler as a system Back with no argument | `SingleEntryHistory`, `crates/flui-native/src/window/web_history.rs`; `WindowHandler::back_requested(&self)`, `crates/flui-platform/src/window/handler.rs:145` |
| `pop_with` of a value of another type pops the page, then the awaiting caller gets `RouteResultError::TypeMismatch` | `RouterHandle::pop_with`, `crates/flui-widgets/src/router/handle.rs:198` |
| `PopScope::on_pop_invoked` receives `(ctx, did_pop: bool)` and no value; `Route::on_pop_invoked(&mut self, did_pop: bool)` carries it | `crates/flui-widgets/src/navigator/pop_scope.rs`, `navigator/route.rs:424` |
| No edit runs application code before it commits; `on_unknown` is the only hook | `RouterUrlOwner::navigate`, `router.rs` |

Four questions follow. Where does a nested router's stack live, so that the outermost Router stays
the presentation's only `UrlOwner` and Back, deep links and restoration agree? Which stack hears a
Back? Where does a guard run, what may it touch, and what opens when it refuses? How does a
`PopScope` receive the pop's typed value? Browser history (Forward, one browser entry per page) is
left to a record of its own: "Scope" below gives the reason and what this record hands it.

## Targets

| Target | Bar | Held by |
|--------|-----|---------|
| Parse a location three `#[nest]` levels deep | no heap allocation beyond the route value's own fields and the decoded copy of an escaped segment that fills one: 0 for a location of unit variants with no query, escaped and non-ASCII literals included (each `#[query]` field reads the query pairs decoded), against 1 `RoutePath` per level for a child parsed from a copied suffix | `a_nested_location_allocates_only_its_values` (`crates/flui-widgets/tests/routable_derive.rs`, `CountingAllocator`) |
| The nested round trip | `from_path(&r.to_path()) == Ok(r)` for 10 000 generated values over two nest levels, a prefix parameter and query fields | `nested_routable_round_trips` |
| One child type under two nests | two variants that nest one child type under two prefixes compile, parse and print by their own prefix, and their runs edit through their own variant | trybuild `routable_ui/pass/one_child_type_under_two_nests.rs`; `two_nests_of_one_child_type_round_trip`, `two_nests_of_one_child_type_edit_their_own_runs` |
| A push inside a run | allocates no more than the same push on a Router with no nest allocates, the frame that builds the page apart, one, two and three runs deep | `perf_a_nested_push_allocates_no_more_than_a_flat_push` (`crates/flui-widgets/tests/outlet.rs`) and `perf_a_push_at_any_depth_allocates_no_more_than_a_flat_push` (`run_depth.rs`), by `HeapCounts` |
| Guard cost | a push or replace calls the guard once per entry it adds, a `go`, a link or a restore once per entry it adds that the stack does not share; a redirect hop restarts the edit at its target and calls the guard once per entry the target adds, so an edit that ends after `h` hops makes at most `(h + 1) × d` calls for a target `d` entries deep, `h ≤ 5`; an allowed push allocates exactly what the same push allocates with no guard | `a_deep_link_is_guarded_entry_by_entry`, `a_go_redirect_guards_each_entry_its_target_adds` (both count calls), `perf_a_guarded_push_allocates_what_an_unguarded_one_does` |
| Redirect bound | at most 5 hops (go_router's default `redirectLimit`); a location the chain already visited is a loop at its first repeat, as go_router's `redirect` finds one; the stack unchanged either way, or the floor at mount | `a_redirect_chain_past_five_hops_is_a_loop`, `a_redirect_back_to_a_visited_location_is_a_loop_at_once` |
| Nesting depth | every level the parse rows reach is placed and forgotten by the same map: at depth 2 and 3 an `Outlet` finds its own run, and a pop on its navigator forgets exactly one entry; an entry's run path holds three levels with no heap allocation | `a_deep_stack_shows_one_shell_for_each_run_and_each_entry_in_the_innermost_outlet`, `a_back_takes_one_entry_and_the_shells_left_with_none` (`crates/flui-widgets/tests/run_depth.rs`), `a_branch_outlet_registers_under_its_branch_run` |
| A refusal with no stack to keep | a cold link, a restored stack or a `recheck` whose bottom entry the guard refuses, the page at `/` under another entry of a link or a restore apart, opens the floor (§5), which is `Router::new`'s value; 0 pages of a refused entry are built | `a_refused_cold_link_opens_the_floor`, `a_refused_restored_bottom_opens_the_floor` (restores `[Admin, Users]` over the floor `Home` and asserts `[Home]`), `recheck_of_a_refused_bottom_opens_the_floor` |
| A refused or looping floor | the floor opens at most once per mount or `recheck`: a guard that admits no entry of the floor's stack from its bottom, `/` apart, or whose chain from it loops (`Home` redirected to `Home`: one guard call) or ends refused, leaves the Router with no entry: `stack()` is empty, `location()` is `None`, `can_pop` is `false` on its blank page, one report names the floor and the chain, `recheck` answers `Recheck::Vacant`, and the next admitted push, replace or `go` replaces the blank page as the stack's bottom; a floor that is a nest variant raises no "run without an `Outlet`" report | `a_refused_floor_leaves_no_entry_and_is_reported`, `a_floor_whose_guard_loops_leaves_the_router_vacant`, `recheck_of_a_looping_floor_answers_vacant`, `an_admitted_push_replaces_the_blank_page`, `a_refused_nest_floor_reports_no_missing_outlet` |
| `recheck` after a sign-out | 0 entries the guard refuses or redirects stay on the stack, whether the redirect's target is admitted, refused or loops | `recheck_cuts_the_stack_below_the_first_refused_entry`, `recheck_drops_a_redirected_entry_whose_target_is_refused`, `recheck_drops_a_redirected_entry_whose_target_loops` |
| Back order | one Back takes one thing, the innermost first (a popup, else an entry), and nothing where a scope refuses, in every row: two levels, a branch, a popup open, a vetoing scope on the shell, a local Router in the top page, a local Router in the shell's chrome, two sibling local Routers with no focus, a hidden one; the Back key, a system Back and a `NavigationOp::Pop` give the same row | `back_pops_the_innermost_entry_first` (a table, `crates/flui-widgets/tests/back_order.rs`) |
| Back and the back button agree | on every page of a run, `PageHandle::can_pop` is `true` exactly when a Back would pop an entry, and the page's `pop` pops the entry a Back pops | `the_runs_bottom_page_can_pop_when_back_would_pop_the_shell` |
| A nested handle edits its run | `push`, `replace` and `pop` on a `RouterHandle<C>` move entries of its own run only; while another entry is above the run or the run is parked, 0 entries move and the edit answers `RouterError::NotCurrent` | `a_nested_handle_edits_its_own_run`, `a_nested_handle_under_another_entry_is_not_current`, `a_parked_runs_handle_is_not_current` |
| Browser Back on the web | a browser Back reaches the same descent as the Back key: the innermost entry of a run first, a local Router's page before its page | `the_browser_s_back_is_asked_of_the_window_that_handles_it` (`crates/flui-native/tests/web_browser/page.rs`), `multi_entry_push_back_forward_and_veto_rollback` (`crates/flui-native/src/window/web_history.rs`); what the descent pops, `back_pops_the_innermost_entry_first` |
| Parked runs | a branched run, active or parked, keeps at most one parked run per other branch (`N − 1` for a child type of `N` branches) and none once its shell leaves; a parked branch keeps the runs parked inside it and brings them back with it; a restore holds the same bound at every level and refuses, with a typed error and before any page is built, a parked run that names no branched run, the active branch, a branch already parked, mixed variants or no entry, whether the restored stack or another parked run holds it | `a_prefix_that_navigates_leaves_each_branch_once`, `parked_runs_leave_with_their_shell`, `a_parked_branch_keeps_the_runs_parked_inside_it`, `a_restored_parked_run_is_refused_by_kind` (a table of the five refusals, at the top level and inside a parked run) |
| Typed results | a value of the wrong type is refused before any edit: 0 pages pushed or popped; a scope that panics during a refusal loses neither the value nor the panic; a `maybe_pop_with` re-entered from its own refusal answers `Busy` with its value, and one whose scope pops the page answers `PoppedByScope` with the value undelivered | `push_for_result_of_another_type_is_refused_before_the_push`, `pop_with_a_value_of_another_type_keeps_the_page`, `a_panicking_scope_in_a_refused_maybe_pop_with_hands_back_the_value_and_the_panic`, `maybe_pop_with_from_its_own_refusal_is_busy`, `a_scope_that_pops_during_a_refusal_answers_popped_by_scope` |
| The API an application writes | a nested level is one `#[nest]` attribute, one `Nested<C>` field and one `Outlet::new(pages)`, which takes no route value: its child type is its page function's parameter; no string location outside the attributes, no navigator key; an `Outlet` mounted under a run of another child type is reported | trybuild `routable_ui/fail/outlet_of_a_type_that_is_not_routable.rs`; `an_outlet_of_another_child_type_shows_nothing` (`crates/flui-widgets/tests/outlet.rs`); `examples/navigation.rs` |
| One Back root | each presentation answers Back through one root: its URL owner, or with none the root navigator of `WidgetsApp::new(home)`; a second root waits, warned, until the first leaves | `a_home_app_takes_back_through_its_root_navigator`, `a_second_back_root_waits_until_the_first_leaves` (`crates/flui-widgets/tests/back_root.rs`) |

## Decision drivers

- one owner for navigation state: a second stack that mirrors the first is the copy that misses
  its source ("Recurring defects": copies of state, state spread over several records);
- the outermost Router stays the presentation's `UrlOwner` (ADR-0330 §2, §5), and every page,
  nested or not, has a path;
- Back, the Back key, a system Back (Android's callback, the browser's sentinel) and a `Pop` intent
  remove the same entry, in the same order, on every host, headless included, and a page's back
  button pops what they pop;
- the frame path is synchronous: a guard runs inside an edit, with no `async`;
- user code (a guard, a `PopScope` callback, a waker) runs with no borrow held, and a panic in it
  leaves the router usable and loses no result and no value (ADR-0287, ADR-0281);
- untrusted input (a URL, a restored stack) is parsed by the route type and guarded before a page
  of it is built, and every loop and collection it can grow is bounded;
- a wrong pairing (an outlet of a type its parent does not nest, a result of another type) fails
  to compile where the type can say so, and is refused before any edit where only a value can;
- the runtime and `flui-platform` name no widget-catalog type (ADR-0083).

## Considered options

Scope:

- **S1.** One record decides nesting, guards, typed results and multi-entry browser history.
- **S2.** This record decides nesting, the Back path, guards and typed results; multi-entry browser
  history is a record of its own (ADR-0546).

Nesting:

- **N1.** A nested router is a run of one flat stack: the outer Router owns every entry, an
  `Outlet` shows the entries of one `#[nest]` variant on a navigator of its own.
- **N2.** Nested Routers own their stacks, and the parent's location is composed from them
  (Flutter's nested `Navigator` with `ChildBackButtonDispatcher`; go_router's `ShellRoute` and
  `StatefulShellRoute`).
- **N3.** `#[nest]` is a path prefix only, and a shell is a layout drawn around the matched leaf
  (Dioxus `#[nest]` with `#[layout]` and `Outlet`, Leptos `ParentRoute` and `Outlet`).
- **N4.** The back stack is application state that the Router displays (Compose Navigation 3,
  SwiftUI `NavigationStack(path:)`).

Guards:

- **G1.** One synchronous guard on the stack's owner, decided for every added entry before the
  edit commits, returning a typed `Guard<R>`.
- **G2.** Guards declared per route type, run parent first (TanStack Router's `beforeLoad`, Leptos
  `ProtectedRoute`).
- **G3.** Asynchronous guards.
- **G4.** A redirect that returns a string location (go_router's `redirect`).
- **G5.** One top-level guard over the literal target of a navigation, that allows or blocks and
  navigates again from a follow-up callback (go_router's `onEnter`, 16.3.0).

Pop results:

- **R1.** The result type is declared on the variant, checked before the edit, and a `PopScope<T>`
  receives `&T`.
- **R2.** Flutter's `PopScope<T>`, with a checked downcast when the callback runs.
- **R3.** One destination type per page that returns a value, pairing push and pop at compile time.
- **R4.** The scope receives `&dyn Any`.

## Decision

Chosen: S2, N1, G1 and R1. Every navigation state lives in the outermost Router's one stack of
`R`; every view of it (a shell's navigator, a page's back button, a `PopScope`'s callback) is
derived from that stack; every Back walks the tree from that stack down; and every check that a
type cannot make runs before the stack changes.

**Scope.** Multi-entry browser history is not decided here. It changes the window contract
(`WindowHandler`, ADR-0254 §4, in `flui-platform`, a Stable crate) and ADR-0255 decision 19, and
the design read of an earlier draft of this record found most of its defects there: keys that
repeat across page loads, a mirror of the browser's position with no owner, `history.go` answers
matched to no request, a browser-UI Back the Navigation API cannot cancel. Nesting, the Back
path, guards and typed results need none of it: the sentinel's `popstate` already reaches the
window's handler as a system Back (`WindowHandler::back_requested`), and §3 makes that Back the
same descent the Back key takes. ADR-0546 decides the browser's history, with ADR-0255 decision 19's
sentinel left to a window without a Router, and keeps the inbound path of a Back
(`back_requested(&self)`, no argument). What this record gives it is one Back path (§3).

This record supersedes, of ADR-0330: in §1, the "Nesting" bullet
(`Settings(SettingsRoute)` becomes `Settings(Nested<SettingsRoute>)`; its "one stack, one URL" is
kept and given its runtime shape here) and the compile-time rejection of every tuple variant (a
`#[nest]` variant may be one); in §2, the "Dialogs" bullet's rule that a popup belongs to the page
beneath it on its navigator, for a popup opened from a page inside an `Outlet` (§2 below); in §3,
the `PageHandle` bullet's definition of `can_pop` for a page in a run (§2 below), the typed-result
block (`RouteResult<T>`'s `Output` and `RouteResultError::TypeMismatch`, after the pop) and its
sentence that the Back key reaches the Router through its pages' `BackIntent`, "which honours
`PopScope` and bubbles to an enclosing navigator" (§3 below); in §4, the "App shells" bullet's
"whose Router owns the app's only navigator" (an `Outlet` places a second one); and the guard
sketched in its "More information" (`Router::guard(|from: Option<&R>, to: &R| -> Guard<R>)` with
`Guard::{Allow, Redirect(R), Deny}`), decided here as §5's shape, with `Refuse`, the word the rest
of the navigation API uses (`NavigationRefused`, `OpenUrlRefused`). ADR-0330 §2's "Inbound URLs"
bullet and §5 stand. Of ADR-0262 §6 it supersedes the
constructor `Router::from_stack` and `RouterError::EmptyStack`: a restore opens over the Router's
floor (`Router::new(floor, page).restore(Restore::new(stack))`, §5), so a restored stack is never
the value a refusal falls back to, and an empty one changes nothing instead of failing.
`RouterHandle::stack`, the application's codec and its fallback stand, and `RouterHandle::save` (§4)
reads what is saved; the stack carried is the
flat one, nested entries included.

### §1. `#[nest]` composes a child route type into the parent's path

```rust
#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/")] Home,
    #[route("/login")] Login { #[query] next: Option<String> },
    #[nest("/settings")] Settings(Nested<SettingsRoute>),
    #[nest("/org/:org")] Org { org: OrgId, route: Nested<OrgRoute> },
}

#[derive(Routable, Clone, PartialEq)]
enum SettingsRoute {
    #[route("/")] Index,
    #[route("/privacy")] Privacy,
    #[route("/colour", returns = Colour)] PickColour,
}
```

- **`Nested<C: Routable>`** (`flui_widgets::router`) is a newtype over the child value: `new`,
  `into_inner`, `Deref<Target = C>`, and `Clone`, `Copy`, `PartialEq`, `Eq`, `Hash` and `Debug`
  each where `C` has it: a parent route derives what its other fields allow, and a route value is
  compared and used as a key (a run's map, §2), which a wrapper without `Eq` and `Hash` would
  forbid. It is the only field type that marks the child, so a `#[nest]` variant names its child
  by type, not by an attribute. The derive recognizes it by the last segment of the field's type,
  `Nested<…>`, whatever path precedes it, so an application's own type named `Nested` in a route
  variant is read as the child field. `new` is
  public, since a push of a nest variant with prefix parameters builds one
  (`AppRoute::Org { org, route: Nested::new(OrgRoute::Members) }`). No view takes a `Nested<C>`:
  an `Outlet` (§2) shows the run its page belongs to, and a value handed to it would be one it
  ignores.
- **Printing.** `to_path` prints the prefix with its parameters filled and joins the child's path;
  a child at `/` prints the prefix alone (`/settings`). The query is the child's: the innermost
  route reads and prints it.
- **Parsing.** `from_path` tries the variant's own `#[route]` patterns first, by the specificity
  ADR-0330 §1 gives, then the `#[nest]` prefixes, more segments first and a literal above a
  parameter. A prefix that matches hands the rest of the path, with the query, to `C`. A child's
  `NoMatch` lets the next candidate try; the first `Param` failure is kept. The child reads a
  borrowed view of the suffix (`RoutePathRef::suffix_after(segments) -> RoutePathRef<'_>`, `&str`
  slices of the same buffer), through a `#[doc(hidden)]` `Routable::__from_ref` the derive
  implements and the default of which copies the suffix for a hand-written impl. Each level reads
  its segments as the canonical text spells them (`RouteSegment`): a literal is compared with the
  escapes decoded byte by byte, and a segment is decoded into a `Cow` only to fill a field. So a
  nested parse allocates what the values need and nothing per level, escaped segments included.
- **The round trip** of ADR-0330 §1 holds through every level, with the same qualification: a
  value whose printed path a pattern tried before its own also matches parses as that pattern's
  value.
- **Back stack.** `Routable::back_stack` keeps its default: every prefix that parses, root first.
  `/settings/privacy` opens `[Home, Settings(Index), Settings(Privacy)]`, which is one flat stack
  (§2).
- **Generated items.** Per nest variant, a `#[doc(hidden)]` zero-sized marker type `M` and
  `#[doc(hidden)] impl __derive::Nest<M> for R` with `type Child = C`, `child(&self) ->
  Option<&C>`, `with_child(&self, child: C) -> Option<Self>` (same variant, same prefix
  parameters) and `prefix(&self) -> Option<RoutePath>` (the prefix with its parameters filled,
  printed, since a parameter's text exists only once printed). The trait is keyed by the
  variant's marker, not by `C`: `#[nest("/a")] A(Nested<C>)` and `#[nest("/b")] B(Nested<C>)` give
  two impls for two markers, where a trait keyed by the child would give `impl Nest<C> for R`
  twice, which coherence rejects (E0119). One child type under two prefixes is a shape an
  application writes (one settings flow under `/me` and under `/admin`); refusing it would make the
  application copy the child type once per prefix, so the derive accepts it. Code that holds a
  route value and no marker reaches its variant through `#[doc(hidden)]
  Routable::__nest_site(&self) -> Option<NestSite<Self>>`, a `match` the derive writes, whose
  answer carries the variant's discriminant and name, the child's `TypeId` and type name, and the
  variant's `Nest::prefix`, a function monomorphized per marker; §2 adds beside them the function
  that builds the child level's handle core. A hand-written impl answers `None`.
- **`From<C>`.** `impl From<C> for R` is generated for a nest variant with no prefix parameter
  when no other nest variant's child type has the same name, so a widget writes
  `AppRoute::from(SettingsRoute::Privacy)`; otherwise a push and a guard's `map` name the variant
  (`AppRoute::Admin(Nested::new(c))`). A macro sees spellings, not types, so the name is the last
  path segment of the child's spelling with its generic arguments: `SettingsRoute` and
  `crate::SettingsRoute` are one name, and neither variant gets `From`; two types of one name from
  two modules get none either. Known limits: one type spelled under two names (an alias, or
  `Nested<Page<a::T>>` beside `Nested<Page<T>>`) gives two `From` impls of one type, which rustc
  refuses (E0119) at the second field, and the author spells both the same way
  (`routable_ui/fail/one_child_type_spelled_two_ways.rs`); an application's own
  `impl From<C> for R` conflicts with the generated one the same way. `result_type` (§6) delegates
  to the child.
- **Compile-time rejections**, each with a `routable_ui/fail/` case or a row of
  `every_refusal_of_a_nest_variant_is_reported_once` (`crates/flui-macros`): `#[nest]` on a
  variant without exactly one `Nested<_>` field; a tuple variant that is not `#[nest]`; a
  `Nested<_>` field in a `#[route]` variant; `#[query]` on any field of a nest variant, the
  child's included, or `returns` after its prefix; a prefix that ends in `/` other than `/`
  itself; a prefix parameter without its field; two nest prefixes of the same shape; a
  `Nested<C>` whose `C` is not `Routable` (a bound on the generated impl, reported on the field).

### §2. A nested router is a run of the outer stack, shown by an `Outlet`

The outermost `Router<R>` owns the only stack: a `Vec<R>`, bottom to top, exactly as ADR-0330 §2
states. A **run** is a maximal sequence of consecutive entries that are the same `#[nest]` variant
with the same printed prefix; inside a run, consecutive entries whose children are the same nest
variant of the child type form a run one level down, and so on for every level the types nest.
`[Home, Settings(Index), Login, Settings(Index)]` holds two runs of one entry each. Each navigator
that shows the stack is a **level**: the outer Router's navigator is level 0, and each `Outlet`'s
navigator is the level of the run it shows. A level places one page per entry that is in no deeper
run there and one page per deeper run, the run's **shell**, built from the run's bottom entry; the
shell's view places an `Outlet` (or, for a branched run, `Branches`, §4), which shows the run's
entries on a navigator of its own.

```rust
Router::new(AppRoute::Home, |route: &AppRoute, ctx| match route {
    AppRoute::Home => home(ctx),
    AppRoute::Login { .. } => login(ctx),
    AppRoute::Settings(_) => SettingsShell::new(
        Outlet::new(|page: &SettingsRoute, ctx| settings_page(page, ctx)),
    ).boxed(),
    AppRoute::Org { .. } => Outlet::new(org_page).boxed(),
})
```

```rust
impl<C: Routable> Outlet<C> {
    pub fn new(page: impl Fn(&C, &dyn BuildContext) -> BoxedView + 'static) -> Self;
    pub fn transitions(self, transitions: impl Fn(/* as Router::transitions */) + 'static) -> Self;
    pub fn transition_duration(self, duration: Duration) -> Self;
}
```

- **The child type is a type, not a value.** `Outlet::new` takes the page function alone, and `C`
  is that function's parameter type (`Outlet::<SettingsRoute>::new(f)` where the function does not
  name it). The run it shows is found through the tree (below), so no argument carries a route
  value the `Outlet` would ignore. `C: Routable` is a bound, reported on the call
  (`outlet_of_a_type_that_is_not_routable.rs`); an `Outlet<C>` mounted under a run of another child
  type, or under no shell, shows nothing and is reported once with both type names.
- **Entry and run identity.** Each entry carries an `EntryKey`, and each run a `RunKey` (both
  `NonZeroU64` newtypes, crate-private to `flui_widgets::router`, minted from the Router's two
  `IdMint<NonZeroU64>`, ADR-0313): never a route value, so two equal values are
  two entries and two equal runs are two runs. An entry records the runs that hold it, outermost
  first: `RouterEntry { key: EntryKey, route: Rc<R>, runs: RunPath }`, where `RunPath` is a
  `SmallVec<[RunKey; 3]>`, so the three levels the parse rows reach cost no heap allocation and a
  deeper type spills to the heap rather than failing. An edit that adds an entry next to a run of
  the same variant and printed prefix at each level gives it that run's key; one that starts a run
  mints a key. A branch switch (§4) keeps the branched run's key, since its shell stays.
- **One map of pages.** The Router's state owns the only record of which page shows what:
  `pages: FxHashMap<RouteId, PageContents>`, with `enum PageContents { Entry(EntryKey), Shell(RunKey) }`, and
  `runs: FxHashMap<RunKey, RunRecord>`, where a `RunRecord` holds the run's depth, the `Outlet`
  that shows it, the `Outlet`s waiting for it, and the results of pushes made into it before an
  `Outlet` registered. A branched run's parked runs
  are the Router's own state (§4). An edit records the runs it starts when it commits.
  `RouteId`s are process-unique, so one map serves every level and every navigator. A page leaves
  the map when its navigator disposes it; a run's record leaves when none of its entries is on the
  stack or in a parked run, at any depth (§4).
- **How an `Outlet` finds its run.** Whoever places a shell builds it under `RunScope`, an
  inherited scope (crate-private) that holds the run's `RunKey` and its handle core: a level
  placing a `PageContents::Shell` page, or `Branches` placing a branch (§4). An `Outlet` reads the
  nearest `RunScope` in `init_state`, and again in `did_change_dependencies` when the scope names
  another run; the scope's level reaches the run only for an `Outlet` of the run's child type
  `C`, and the `Outlet` registers in `runs[key]` and places one page per entry or deeper
  run of that run, recording each page in `pages` (a deep link opens every level in one frame).
  At depth 2, `Tabs(Feed(Item))` is placed as the `Tabs` shell on the outer navigator
  (`Shell(tabs)`), the `Feed` shell by the `Tabs` level (`Shell(feed)`, built under
  `RunScope(feed)`), and the `Item` page by the `Feed` `Outlet` (`Entry(item)`): that `Outlet` reads
  `RunScope(feed)` and so never registers under the `Tabs` run. The outer Router's edit tells each
  registered `Outlet` of each change to its run.
- **Every page operation reaches the map.** A pop a level's navigator makes (a swipe, a
  `PageHandle::pop` of an inner page) reaches the Router through that navigator's observer, which
  looks the page up in `pages`: an `Entry(key)` forgets that one entry. A shell page at any level
  handles a pop internally while its run holds more than one entry, as a route with local history
  does (ADR-0025; Flutter's `LocalHistoryRoute`, `routes.dart:930-971`): a pop of the shell page
  (its `PageHandle::pop`, its navigator's `maybe_pop`) pops the run's top entry, and the shell's
  edge swipe is off while it does, as Flutter's `popGestureEnabled` is off for a route that
  `willHandlePopInternally` (`routes.dart:1910-1934`). So a navigator's observer sees a `Shell`
  page leave only when its run holds one entry, and it forgets that one.
- **A handle per level edits its own run.** Under an `Outlet<C>`, `Router::<C>::of(ctx)` answers a
  `RouterHandle<C>` bound to the `RunKey` its `RunScope` holds. Its reads are the run's: `stack`,
  `current` and `location` read the children and the child's path, a parked run's included. Its
  edits move the run's entries and no other: `push(c)` adds, above the run's top entry, that entry
  with its child at this level replaced by `c` (`with_child` composed through the levels above),
  `replace(c)` replaces the run's top entry, `pop` pops the run's top entry and, at the
  run's last entry, the shell with it, as Back does, and `go(c)` replaces the run's entries with the
  wrapped location's back stack inside the run. The run is **current** while the flat stack's top
  entry is one of its entries (a run that holds the top run is current too); while another entry is
  above it (`Login` pushed over a `Settings` run) or while it is parked, every edit answers
  `RouterError::NotCurrent` and moves nothing, as ADR-0330 §3's `PageHandle` acts only while its
  route is on top. `pop` answers `Ok(false)` only where the outer `pop` does, at the flat stack's
  last page; a handle whose run has left answers `RouterError::Disposed`. `RouterHandle<R>` keeps
  one shape over an erased core (`Rc<dyn StackCore<R>>`), so the outer and nested handles are one
  type per route type; a nested level's core is built by the `NestSite` of its run's variant (§1)
  and handed down in `RunScope`, so two variants that nest one child type give their runs two
  cores, each composing `with_child` through its own variant. Every edit, at any level, is one
  edit of the outer Router: one `Editing` count, one guard pass (§5), one announcement.
- **An outer edit that continues the top run extends it.** Pushing `AppRoute::Settings(..)` while
  the top is a `Settings` run pushes an inner page; the shell stays.
- **`can_pop` follows Back.** On a page of a run, `PageHandle::can_pop` is whether a Back would pop
  an entry from it: `true` when the flat stack holds an entry below the page's entry, so the run's
  bottom page answers `true` when the shell has a page below it, and its back button pops the
  shell with the run's last entry. Flutter's `ShellRoute` shows no back button there although
  system Back pops the shell (flutter/flutter#144687, open). The shell page's `can_pop` is the
  same question asked of the run's top entry.
- **Popups inside an Outlet.** A popup a page of a run opens (`PageHandle::push_popup`) is held by
  the outer Router's navigator, above the shell, so its barrier covers the window as Flutter's
  `showDialog` covers it by default (`useRootNavigator = true`, `material/dialog.dart:1628`). It
  belongs to the entry on top as it opens: a Back pops it before that entry, a dismissal of that entry
  takes it, and every Router edit
  pops the popups above the outer navigator's top page, and above that of each `Outlet` over the
  innermost one, before it moves an entry
  (`dismiss_popups`), whichever level made the edit. A page under a popup is not current
  (`PageHandle::is_current` reads its shell's state too), so its `pop` and `pop_with` act only once
  the popup is gone, as ADR-0330 §3 states for one navigator.
- **Failure paths.** A run on the stack whose shell page has been built and mounts no `Outlet` (or
  `Branches`, for a branched run) by the end of the frame that first lays it out is reported once
  (`tracing::error!`,
  naming the variant), and its entries stay on the stack; a Router that holds no entry (a refused
  floor, §5) has no run and reports none. A second `Outlet` for one run shows nothing and waits
  in the run's record. An `Outlet` that unmounts while its run is on the stack (the shell rebuilt
  without it) removes its pages from `pages`, and the run passes to the newest `Outlet` still
  waiting for it, which places them again and rebuilds, or else to the next that registers.
- **A local Router stays.** A `Router<S>` built with `Router::new` inside a page is still the
  URL-less local flow of ADR-0330 §2 (a wizard), with its own stack, guard, mints and map. The
  two are told apart by their constructors: an `Outlet` takes a page function and owns nothing; a
  `Router` takes a floor value and owns its stack.

### §3. Every Back descends from the presentation's Back root

- **One path.** The Back key and a pointer's back button (`BackIntent`, whose default action is
  this descent; a widget that overrides the intent, such as a text field or an open menu, still
  takes it first), a system Back (`WindowHandler::back_requested`: Android's callback, the
  browser's sentinel `popstate`, the headless window's `simulate_system_back`) and a
  `NavigationOp::Pop` all reach `UrlOwnerSlot::pop_back`, in `flui-view`, through
  `UiRuntime::handle_system_back` or the intent, on every host, headless included.
- **One Back root per presentation.** `UrlOwnerSlot::register_back` and `BackRegistration` are
  replaced by `UrlOwnerSlot::register_back_root(&self, root: Rc<dyn BackParticipant>) ->
  BackRootRegistration`. A navigator built under no page registers as the root: the navigator of
  the Router that owns the URL (which is built under no page, `url_slot`, `router.rs:399`) and the
  home navigator of `WidgetsApp::new(home)`. Every other `Navigator` (an `Outlet`'s, a local
  Router's, a popup's) is built under a page and registers with that page's navigator instead.
  The rule reads the tree in `did_change_dependencies` as well, so a navigator a `GlobalKey` moves
  into or out of a page changes place with it. The slot holds the rule for two roots: it keeps
  its registrations oldest first and answers `pop_back` and `handles_back` through the oldest
  live one only, and a second registration is warned once and waits until the first leaves, as a
  second URL owner does (`UrlOwnerSlot::register`, `url_owner.rs:146-167`). So a presentation has
  one Back root whether or not it has a URL owner, and the Back key in the second root's page
  also reaches the first.
- **The descent.** The root, in `flui-widgets`, builds the **current chain** of its level: a popup
  above the top entry, else the top entry's page at the innermost level, then each shell outward
  to the root's own page. A local Router registers with the `PageScope` it is built under, not with
  the slot, so the chain's pages list every local Router built in them, one in a shell's chrome
  (outside its `Outlet`) included. The `Outlet` is listed beside them, so a run's page that holds the
  focus goes before a Router in the chrome, and a Router in the chrome that holds it goes before the
  run. Of those, the **candidates** are the shown ones: a Router below
  a hidden scope (a `Visibility` that hides while it keeps its size, an `Offstage`, a
  parked `Branches` slot) is never entered. The descent tries the candidates in one order:
  1. the candidate whose subtree holds the primary focus;
  2. then the others by **activation**, latest first. A Router is activated when a pointer down
     lands in its subtree (a passive listener around its navigator, outside the gesture arena),
     when focus enters its subtree, when it mounts, and when it is shown again (its hidden scope
     lifts: a tab selected). The stamp comes from a presentation-wide `IdMint`, so two Routers
     never share one, and mount order, which is tree order, settles two Routers no one has touched.

  A candidate it enters is asked the same way from its own top entry. The first Router reached that
  has a page to pop, or a scope that refuses, takes the Back; a candidate with neither is passed
  over for the next, and with none left the level pops its own top entry. `handles_back` asks the
  same descent, so it is `true` while any shown candidate or the level can take a Back, and Android
  does not leave the application while a sibling flow still has a page.
- **What the order follows.** Android's `OnBackPressedDispatcher` calls its callbacks "in reverse
  order in which they were added", only the enabled ones, and a lifecycle-aware callback is enabled
  only while its owner is at least `STARTED`; between sibling fragments, one primary navigation
  fragment per layer takes Back, set explicitly with `setPrimaryNavigationFragment`, the innermost
  layer first. Flutter's root `BackButtonDispatcher` asks its children latest `takePriority` or
  `deferTo` first (`router.dart:995-1017`, `:1048-1068`), and `NavigatorPopHandler` is a `PopScope`
  that vetoes while its nested navigator can pop and leaves the choice of navigator to the
  application's `onPop` (`navigator_pop_handler.dart:102-135`). The activation stamp is the same
  "latest wins" with no call to make: hiding replaces Android's lifecycle gate, and focus or a touch
  replaces `takePriority` and `setPrimaryNavigationFragment`.
- **The hidden scope.** `IndexedStack`, `Offstage`, `Visibility` (while it hides and keeps its
  child mounted) and `Branches` install a crate-private hidden scope over the children they do
  not show, as Flutter's `IndexedStack` wraps each unselected child in a `_VisibilityScope` read
  by `Visibility.of` (`indexed_stack.dart:91-110`). `IndexedStack` and `Offstage` wrap every child
  whether or not it is shown, so a change of selection keeps each child's state; the scope takes
  its child's local key, so a keyed child list still reconciles by key. A navigator reads the
  scope when it mounts and in `did_change_dependencies`, so a change of selection both hides one
  Router and activates the other.
- **The replaced form.** The slot's list of `BackParticipant`s, walked in reverse registration
  order, is deleted with `UrlOwnerSlot::register_back` and `BackRegistration`; `BackParticipant`
  keeps one implementer per presentation, the Back root. There is one form, so no `docs/gaps.md`
  entry is left for the old one.
- **A browser Back is a Back.** The browser holds one entry per page of a Router (ADR-0546). A Back
  over one entry is a system Back: the descent pops (or a scope refuses), and a refusal puts the
  browser's position back. A window without a Router keeps the sentinel (ADR-0255 decision 19), and
  so does a Router's one entry while something on it takes Back: a dialog, a `PopScope`, a local
  Router (ADR-0546 §2). A browser Back over a page therefore pops a local Router's page and a run's
  innermost entry as the Back key does, and every scope consulted hears `Refused` once on a veto, on
  every host. A jump of several entries is a `go`.
- **What a pop consults.** A pop consults the `PopScope`s of every page that would leave (the inner
  page and, at the run's last entry, the shell); one veto refuses it, and every scope consulted
  hears `Refused`. An `Outlet`'s navigator is never a Back root: it registers with the shell's page.

### §4. Branches keep the runs of the tabs not shown

```rust
#[derive(Routable, Clone, PartialEq)]
enum AppRoute {
    #[route("/login")] Login,
    #[nest("/", branches)] Tabs(Nested<TabRoute>),
}
#[derive(Routable, Clone, PartialEq)]
enum TabRoute {
    #[nest("/feed")] Feed(Nested<FeedRoute>),
    #[nest("/search")] Search(Nested<SearchRoute>),
}
```

- `branches` requires every variant of the child type to be a `#[nest]`: the child's derive
  implements `__derive::Branched` only then, with `branch(&self) -> usize`, and the parent's derive
  bounds the field on it, so a branch that is not a nest does not compile.
- Inside a branched run one branch is active: the branched run's entries on the flat stack are all
  of that branch, and they form the branch's run one level down. An edit that puts an entry of
  another branch on top of the run switches: the leaving branch's run, its `RunKey` and its
  entries' `EntryKey`s with it, moves to the branched run's parked runs, and the target branch's
  parked run comes back when the edit's target is the branch root (a tab tap: `go("/search")`), or
  is replaced by the edit's stack when it names a deeper location (a link into the branch). This
  is go_router's `StatefulShellRoute.goBranch` with `initialLocation: false`. The entries of a
  parked run that comes back are entries the edit adds, so the guard (§5) runs on each of them. A
  `push_for_result` of a branch root adds an entry of its own, which answers the caller, and
  replaces what is parked. A replacement takes the entry it replaces and parks the ones below it. A
  branch whose prefix has parameters comes back for the values its top entry has. A stack an edit
  goes to, or the Router opens on, is of one branch: the entries under its top one that are of
  another, a page at `/` in a back stack for one, are left out.
- **Which run an entry goes on with.** An entry an edit adds continues the runs of the entry below
  it, as in §2. A branched run of its variant and prefix that the edit takes off the stack and no
  entry below holds is its next choice, the topmost of several: its shell, the one on the screen,
  stays with what is parked in it, whatever else
  the edit takes away. So `go("/search")` over `[/about, /]` and a replacement of a page over the
  tabs both switch the tabs that were there, and their shell keeps its page and its slots: what is
  under it is replaced there (`a_go_that_takes_the_page_under_the_tabs_keeps_their_pages`,
  `a_go_that_puts_another_page_under_the_tabs_keeps_their_pages`). The entry's own branch comes
  back only when the edit names its root last: a location with the page at `/` under it, `/about`
  say, shows that page alone, and what was parked for its branch gives way.
- **Owner and bound.** The Router's state holds the parked runs, `parked: Vec<Parked<R>>`, each
  under the `RunKey` of its branched run, which a switch keeps since the shell stays, and the index
  of its branch. Of `BRANCHES` branches, the variants of the child type, one is active, and an
  active branch has no parked run, so a branched run holds at most `BRANCHES − 1`, each no longer
  than when it was parked.
  They leave with the shell: when the run's last entry leaves the flat stack (a pop, a `go`
  elsewhere, a `recheck` cut), its parked runs are dropped, their pages unmount and their pending
  results resolve to `None`.
- **A parked run keeps the runs parked inside it.** A branch's run can hold a branched run of its
  own (tabs inside a tab). Parking the outer branch moves its entries, with their `RunPath`s, into
  the parked run, and the `RunRecord`s of the runs inside them stay in `runs`, the inner branched
  run's parked runs included: a park drops nothing. When that branch comes back, its inner
  branched run comes back with its parked runs; when an edit replaces it with a deeper location,
  or its outer shell leaves, it is dropped with every run parked inside it, at every depth, their
  pages unmount and their pending results resolve to `None`. The bound holds at each level: a
  branched run, active or parked, holds at most `BRANCHES − 1` parked runs. The levels are as many
  as the route types nest, since `Nested<C>` holds `C` inline and a route type that nests itself,
  directly or through another, does not compile (E0072), so the parked runs a Router can hold are
  bounded by its types.
- **Where `Branches` places pages.**
  `Branches::new(page: impl Fn(&TabRoute, &dyn BuildContext) -> BoxedView)` takes the shell's
  `Outlet` place and, like it, no route value. It has no navigator: it keeps one slot mounted per
  run one level inside the branched one, that of the top entry and those parked, and builds each
  slot's view from that run's bottom entry's child under `RunScope` of that run's `RunKey`. A slot
  not shown is under the hidden scope (§3), out of focus order and with its tickers muted, so a tab
  keeps its scroll and state, and is not built again until it is shown. The branch's own `Outlet`,
  in the slot, reads that `RunScope` and registers under the branch's run, not under the branched
  run (`a_branch_outlet_registers_under_its_branch_run`), and its pages enter `pages` as entries of
  that run, parked or not; none of a slot not shown is current. A parked run is never on the flat
  stack, so Back never reaches it, and its handle answers `NotCurrent` (§2). The entries a
  `recheck` cuts from a parked run take their pages with them at once, without an exit transition.
  A page popped before its slot goes out of sight ends its exit after the frame that hides the
  slot, since the ticker of that exit stands still (`a_page_popped_as_its_branch_is_hidden_leaves`).
  A `PopScope` in a slot's shell is asked and told of the pops of its branch alone, though its page
  is the one around `Branches` (`a_scope_of_a_shell_answers_for_its_own_branch`).
- **A branch whose prefix has parameters** may hold two runs on the stack, `/user/7` under
  `/user/3`. Each has its slot, the upper one shown. No page stands for the upper one, so a pop of
  its last entry is the Router's own: it asks the pages in the slot and the scopes in the slot's
  shell, takes the entry off the stack
  and completes its result (`a_pop_goes_back_to_the_shell_below_in_the_branch`).
- **Restoration carries the run starts and the parked runs as untrusted input.**

```rust
pub struct Restore<R> { /* stack: Vec<R>, run_starts: Vec<RunStart>, parked: Vec<ParkedRun<R>> */ }
impl<R: Routable> Restore<R> {
    pub fn new(stack: Vec<R>) -> Self;
    /// Open `stack[start.at()]`, and what is above it, in a run of its own.
    pub fn start_run(&mut self, start: RunStart) -> Result<(), RunStartError>;
    /// Attach a parked run to the branched run of depth `run.depth()` whose bottom entry is
    /// `stack[run.at()]`.
    pub fn park(&mut self, run: ParkedRun<R>) -> Result<(), ParkedRunError>;
    pub fn stack(&self) -> &[R];
    pub fn run_starts(&self) -> &[RunStart];
    pub fn parked(&self) -> &[ParkedRun<R>];
}
pub struct RunStart { /* at: usize, depth: usize */ }
impl RunStart {
    pub const fn new(at: usize, depth: usize) -> Self;
    pub const fn at(&self) -> usize;
    pub const fn depth(&self) -> usize;
}
pub struct ParkedRun<R> { /* at, depth, entries: Vec<R>, run_starts, parked: Vec<ParkedRun<R>> */ }
impl<R: Routable> ParkedRun<R> {
    pub fn new(at: usize, depth: usize, entries: Vec<R>) -> Self;
    /// `Restore::start_run` for `self.entries()`, at a depth below this run's.
    pub fn start_run(&mut self, start: RunStart) -> Result<(), RunStartError>;
    /// Attach a run parked inside this one: its branched run's bottom entry is
    /// `self.entries()[run.at()]`, at a depth below this run's.
    pub fn park(&mut self, run: ParkedRun<R>) -> Result<(), ParkedRunError>;
    pub fn at(&self) -> usize;
    pub fn depth(&self) -> usize;
    pub fn entries(&self) -> &[R];
    pub fn run_starts(&self) -> &[RunStart];
    pub fn parked(&self) -> &[ParkedRun<R>];
}
#[non_exhaustive]
pub enum RunStartError {
    NotOneRun { at: usize, depth: usize }, // `at` and the entry below it are in no run of `depth`
    Started { at: usize },                 // a second start for one entry
    AfterPark,                             // a run is parked already
}
#[non_exhaustive]
pub enum ParkedRunError {
    NoBranchedRun { at: usize, depth: usize }, // no branched run of `depth` starts at `at`
    Empty,
    MixedRun { index: usize },       // entries[index] leaves the run's variant, prefix or branch
    ActiveBranch { branch: usize },  // the branch the parent's entries show at that depth
    BranchParked { branch: usize },  // a second run for one branch of one branched run
}
impl<R: Routable> Router<R> { pub fn restore(self, restore: Restore<R>) -> Self; }
impl<R: Routable> RouterHandle<R> { pub fn save(&self) -> Restore<R>; }
```

  `RouterHandle::save` reads the stack, its run starts and what is parked in one moment, before
  any code of a route runs, and `Router::restore` takes the answer as it is, so an application
  that reopens in its own process has nothing to put together. One that writes it down reads the
  three parts of it.

  A **run start** names an entry that is in a run of its own although its variants and prefixes
  continue those of the entry below. `PageHandle::dismiss` of a page from between two runs leaves
  two so, each with its shell and its tabs. The routes read as one run then, which shows one
  branch and would hide the entries of the other, so the stack alone does not say it. `at` is the
  entry's place and `depth` that of the outermost run it starts; the runs inside start with it.
  `save` lists a start only where the routes do not show one, so a stack saved without starts
  opens as its routes read. Whether a start fits is judged by the entry and the one below it, so
  starts go in in any order; what is parked is placed by the runs they make, so a start after a
  `park` is refused as `AfterPark`. Where another entry above hides the one a start names, the first
  entry shown above it takes the start over if it is in the run that starts, and it is dropped if not.

  A parked run names its branched run by its **parent**, the sequence that holds that run's bottom
  entry, and two numbers: `at`, the index of that entry in the parent, and `depth`, the branched
  run's depth as its `RunRecord` holds it (§2), since one entry can be the bottom of two branched
  runs (`Tabs(Feed(Library(Albums)))` is the bottom of the `Tabs` run and of the `Library` run).
  The parent of a run `Restore::park` attaches is the restored stack; the parent of a run
  `ParkedRun::park` attaches is the parked run it is attached to, whose `entries` it indexes. Its
  branch is named by its entries: every entry must be the branched run's variant with its printed
  prefix down to the branched level, all of one branch, and not the branch the parent shows there.
  Both `park`s check the same five rules against the parent before they keep the run, so a
  refusal costs one typed error, the rest of the restore stands, and a parked run that
  `Restore::park` refuses takes the runs parked inside it with it. The branch rules make
  `BRANCHES − 1` parked runs per branched run, at each level, the most a restore can attach, the
  bound a running Router holds. The rules are read on the entries the Router opens: an entry
  that one above it hides, of another branch of one branched run, is not opened and starts no
  run. The guard is asked about the entries of each restored parked run as the Router opens,
  after those of the stack and with the cause `Restore`, an outer run before those inside it,
  since `Branches` builds their pages in the first frame. A run is cut below the first entry it
  does not admit, a redirect counting as a refusal, as in `recheck`, and one with none left is
  dropped. A restored parked run is dropped with its branched run, the runs parked inside it
  included, if the mount's guard pass admits no entry of that run or redirects the stack.
  `Restore::parked` of what `save` read answers the same tree, with each top-level `at` taken from
  the flat stack and each nested `at` from its parent's entries, so a stored restore point
  round-trips.

### §5. A guard decides an edit before it commits

```rust
impl<R: Routable> Router<R> {
    /// `floor` is the bottom value every refusal with no stack to keep falls back to (below).
    pub fn new(floor: R, page: impl Fn(&R, &dyn BuildContext) -> BoxedView + 'static) -> Self;
    pub fn guard(self, guard: impl Fn(&Navigation<'_, R>) -> Guard<R> + 'static) -> Self;
}
impl<R: Routable> RouterHandle<R> {
    /// Run the guard over the stack and the parked runs again, after the state it reads changed
    /// (a sign-out).
    pub fn recheck(&self) -> Result<Recheck, RouterError>;
}
#[non_exhaustive]
pub enum Recheck { Unchanged, Cut, Redirected, Floor, Vacant }

pub struct Navigation<'a, R> { /* from: Option<&'a R>, to: &'a R, cause: NavigationCause */ }
impl<'a, R> Navigation<'a, R> {
    /// The flat stack's top before the edit; `None` at mount and on a vacant Router.
    pub fn from(&self) -> Option<&'a R>;
    /// The entry being decided.
    pub fn to(&self) -> &'a R;
    pub fn cause(&self) -> NavigationCause;
}
#[non_exhaustive]
pub enum NavigationCause { Push, Replace, Go, Link, Restore, Floor, Recheck }
#[non_exhaustive]
pub enum Guard<R> { Allow, Redirect(R), Refuse }
impl<R> Guard<R> {
    /// A child type's answer as its parent's: `Redirect(c)` becomes `Redirect(f(c))`.
    pub fn map<S>(self, f: impl FnOnce(R) -> S) -> Guard<S>;
}

// added to RouterError and, for intents, to NavigationRefused
RouterError::Refused { to: RoutePath }
RouterError::RedirectLoop { chain: Vec<RoutePath> }
RouterError::InGuard
RouterError::NotCurrent           // §2: a nested handle whose run is covered or parked
NavigationRefused::Refused(RoutePath)
NavigationRefused::RedirectLoop(Vec<RoutePath>)
```

- **One guard, on the stack's owner.** Only the outermost Router (and a local Router, for its own
  stack) takes a guard. A nested level is guarded by the outer function, which delegates by
  `match`: `AppRoute::Settings(s) => settings::guard(s).map(AppRoute::from)`. The guard exists
  before any page mounts, so a cold link, a restored stack and an entry of a run whose `Outlet` is
  not mounted yet are all guarded.
- **What it runs on.** Every entry an edit adds, bottom to top: a push's or replace's value, and
  each entry of a `go`'s, a link's or a restored stack that the current stack does not share. A
  pop adds nothing and is the `PopScope`'s to refuse. `recheck` runs it over the whole stack,
  bottom to top, then over each parked run, outer level first, then the runs parked inside it.
- **What it decides, after mount.** `Allow` admits the entry. `Redirect(target)` restarts the edit
  at `target` with the same kind (a push pushes the target, so Back returns where the user was; a
  `go`, a link or a restore goes to the target's back stack) and counts a hop. A redirect is the
  Router's, so one of an edit a run's handle made leaves the run: it may name any route. `Refuse`
  refuses the edit: `RouterError::Refused` or `NavigationRefused::Refused`, the stack unchanged. Of
  the page at `/` under another entry either answer leaves that page out (**The root**, below), and
  "the bottom entry" of a stack is from here on the one left at its bottom.
- **The floor, where no stack is left to keep.** At mount there is no stack to leave unchanged,
  and after a `recheck` the stack may have no admitted bottom. The Router's **floor** is the value
  `Router::new` takes, kept apart from every stack it opens with: a cold link and a
  restore (`Router::restore`) replace the stack the Router opens with and never the floor. So the
  floor is never the linked or restored bottom, and a refused restored bottom does not fall back to
  itself; `Router::from_location` has no other value to fall back to, so its floor is the bottom of
  the stack it derives. At mount the guard runs over the stack the Router opens with (a cold link,
  cause `Link`; a restored stack or the one `Router::from_location` derives, `Restore`; the floor's
  back stack, `Floor`), bottom to top: a refused entry above the bottom cuts the stack below it, so
  its page and the ones above are never built; a refused bottom entry, or a chain that loops, opens
  the floor's back stack instead, guarded with `Floor` and cut the same way. The parked runs a
  restore brings are asked about after the stack, each cut the same way (§4). An empty restored
  stack restores nothing, so the Router opens as it would without it (ADR-0262 §6). go_router reaches the same state and answers it in
  three releases: 16.3.0 restored `_lastMatchList`, losing the stack (`parser.dart:160-178` at
  `9ec29b6`); 17.0.1 restores the delegate's current configuration (`parser.dart:163-188` at
  `2fb88d6`); with none, an initial link blocked by `onEnter` becomes an error route, typed
  `BlockedInitialNavigationException` since 17.4.0, which the application recovers from in
  `onException` (`parser.dart:121-144`, `misc/errors.dart:35` at `ba64ee8`). A FLUI Router always
  has a floor, so the application's recovery is the floor.
- **The root** does not hold back what is above it. Every location has the page at `/` below it, so
  a guard that protects that page and redirects to a sign-in one would meet it again under the
  target: `/login` opens over `/`, which redirects to `/login`, a loop. When the guard refuses or
  redirects the page at `/` under another entry, the edit goes on without it, and the guard is
  asked about the rest: a signed-out application opens on `[Login]`. It holds for every stack an
  edit goes to and for what the Router opens with, not for entries that stay: `[Home, Admin]` after
  a sign-out goes to `[Home, Login]` until a `recheck`, which cuts at the first entry it does not
  admit, `/` included. A redirect of the root to a page meant to stand in for it (`/` to
  `/dashboard`) puts nothing under the pages above; that is `back_stack`'s to say, since the guard
  cannot tell it from a sign-in. An entry at any other location keeps what is above it from opening.
- **The floor opens once.** A mount or a `recheck` opens the floor at most once, and its pass
  (cause `Floor`) is the last: nothing that pass meets opens the floor again. In it a refused entry
  above the bottom cuts as at mount, and a `Redirect` of the bottom entry goes to the target's back
  stack in a chain of the pass's own, bounded as every chain is (**Loops**, below). The Router goes
  vacant when the floor's bottom entry is refused, when its chain loops (a guard that redirects
  `Home` to `Home` repeats `Home` at the first hop, so the guard is called once), or when the chain
  ends at a refused bottom. A Router opened with no link and no restore starts at this pass. So a
  mount makes at most two guarded passes, the opening stack's and the floor's, a `recheck` its own and
  the floor's or that of the go it redirects to, and ends.
- **A floor its guard does not admit leaves the Router vacant.** The Router places one blank page
  that is no entry and shows no route: the refused value is not on the stack, so `stack()` answers
  an empty `Vec` (which a later restore opens as the floor), `location()` and `current()` answer
  `None` and the presentation publishes no location, `can_pop` is `false` on the
  blank page, and a Back finds nothing to pop at this Router. The Router reports it once (`tracing::error!`, naming the floor
  and, for a loop, the chain), and `recheck` answers `Recheck::Vacant`. The next edit the
  guard admits (a push, a replace or a `go`, with `from` `None`) puts its entries on the empty
  stack, and its bottom entry's page replaces the blank page;
  a `pop` answers `Ok(false)`. With no entry there is no run, so a floor that is a nest variant
  raises no "run without an `Outlet`" report (§2).
- **`recheck` never keeps a refused entry.** It is the whole Router's, from a run's handle too, a
  covered one included. The guard runs over the flat stack bottom to top and
  stops at the first entry it does not admit. That entry and every entry above it leave in one
  edit, committed before any other user code runs, whatever comes next, and their pending results resolve to `None`. The
  popups of the page that is then on top go too, as in a `go`. A `Refuse` leaves the
  stack cut there (`Recheck::Cut`). A `Redirect(target)` then goes to `target` from the cut stack,
  as a `go`: admitted, it answers `Recheck::Redirected`; refused or looping, the cut stack stays as
  it is (`Recheck::Cut`) and the refusal is logged with its chain. When the first entry not
  admitted is the bottom one, nothing is left to cut to: the floor opens as at mount
  (`Recheck::Floor`), or the Router goes vacant (`Recheck::Vacant`); a page the guard admitted
  while the popups above were dismissed stands instead (`Recheck::Cut`). So a protected page never
  stays on screen after a sign-out, whether its redirect works or not. Each parked run is then
  guarded bottom to top and cut below its first refused or redirected entry (a parked run shows
  nothing to redirect), outer level first, then the runs parked inside what is left of it: the
  entries cut leave, their offstage pages unmount and their pending results resolve to `None`; a
  cut that removes an inner branched run's bottom entry drops the runs parked under it, and a
  parked run left empty is dropped.
- **Loops.** A chain of more than 5 redirects, or one that reaches a location it already visited,
  is `RedirectLoop` with the chain; nothing is applied, the floor opens at mount unless the chain is
  the floor pass's own, which leaves the Router vacant (above), and a `recheck` keeps its cut.
  These are the
  bounds of go_router's `redirect`, which throws at the first repeat (`redirects.contains`) and at
  `redirectLimit` (`configuration.dart:598-614` at `ba64ee8`); its `onEnter` chain is bounded by
  the count alone (`parser.dart:565-585`).
- **Decide, then commit.** The guard runs before the stack or the navigator is touched. It
  receives `Rc` clones of the entries (`RouterEntry::route` is already an `Rc<R>`), so no borrow of
  the stack is held while it runs. An edit made from inside the guard is refused with
  `RouterError::InGuard` (an intent with `Busy`). A guard that panics leaves the stack and the
  pages as they were (a `recheck` whose cut is committed keeps the cut), the `Editing` count is released by its guard on the unwind, no `RouteResult`
  was created, and the panic reaches the caller of the edit; at mount it fails the Router's
  `create_state`, as any panic there does.
- **Synchronous.** A check that needs the network is not a guard: the application redirects to a
  page that waits and calls `recheck` or `go` when the answer arrives. Leptos's `ProtectedRoute`
  expresses the same wait as `condition() -> None`.
- **Results across a redirect.** A `push_for_result::<T>` redirected to a route that declares
  another result type (§6) resolves to `None` when the target leaves; one redirected to a route of
  the same type resolves to the target's value.

### §6. A pop's result is typed by its variant, and `PopScope<T>` receives it

- **Declared on the variant.** `#[route("/colour", returns = Colour)]` declares the type a page
  of that variant returns; a variant that declares none returns `()`. The derive implements
  `Routable::result_type(&self) -> ResultType`, delegating through `#[nest]`; a hand-written impl
  answers `()` by default. A `PopupRoute<T>`'s type is its `T`.

```rust
#[derive(Clone, Copy, Eq)] // and Debug, Display: its name
pub struct ResultType { /* id: TypeId, name: &'static str; equal by id */ }
impl ResultType {
    pub fn of<T: 'static>() -> Self;
    pub fn name(&self) -> &'static str;
}
// added to RouterError and PageError
RouterError::ResultType { declared: ResultType, asked: ResultType }
PageError::ResultType { declared: ResultType, asked: ResultType }
```

- **Checked before the edit.** `RouterHandle::push_for_result::<T>(route)` refuses a `T` other than
  `route.result_type()` with `RouterError::ResultType` and pushes nothing.
  `RouterHandle::pop_with::<T>` and `PageHandle::pop_with::<T>` refuse a `T` other than the top
  page's type with `ResultType` and pop nothing. Since a mismatch can no longer reach a
  `RouteResult`, `RouteResultError` is deleted and `RouteResult<T>` resolves to `Option<T>`.
- **Owned by the entry.** The Router holds an awaited result with its entry, not with the page that
  shows it, and completes it with `None` when the entry leaves without a value. An entry no `Outlet`
  has placed yet, and one whose `Outlet` another replaces, therefore deliver their value, and a
  replacement of a run's bottom entry by the run's own handle, which keeps the shell page, ends the result of the entry it
  replaced. The waker runs after the navigator's history is released.
- **A pop that may be refused hands its value back.**

```rust
impl PageHandle {
    pub fn maybe_pop_with<T: 'static>(&self, value: T) -> Result<MaybePopped<T>, PageError>;
}
#[non_exhaustive]
pub enum MaybePopped<T> {
    Popped,
    Refused(RefusedPop<T>),
    /// A scope's callback popped the page while it heard this refusal; the value was not delivered.
    PoppedByScope(RefusedPop<T>),
    /// None of the page's scopes was asked and nothing left with the value: the page is covered; it
    /// is the Router's last page and no scope of it refuses; the guard is deciding; an entry of its
    /// own history (an open drawer) went in its place; or the page moved as it was asked.
    NotAsked(T),
    /// The page's scopes are hearing a pop already; nothing was asked of them.
    Busy(T),
}
#[must_use = "a refused pop hands back its value and the first panic of its scopes"]
pub struct RefusedPop<T> { /* value: T, panic: Option<CaughtPanic> */ }
impl<T> RefusedPop<T> {
    pub fn into_parts(self) -> (T, Option<CaughtPanic>);
}
```

  A `PopScope` veto returns the value to the caller, which can ask the user and pop with it
  again. The scopes hear the refusal with the value lent before it is returned, each under
  `FirstPanic`; a scope that panics does not unwind through `maybe_pop_with`, which would drop the
  value, but comes back beside it as a `CaughtPanic` (`#[must_use]`), and `into_parts` is the only
  way to the value, so the caller stores the value before it raises the panic.
- **Re-entry is typed.** While a page's scopes hear a pop, the page's route marks itself
  delivering (a `Cell<bool>`, owner-local as ADR-0323 §1 asks, cleared by a drop guard on every
  exit, an unwind included). A `maybe_pop_with` on that page made from one of those callbacks asks
  no scope and answers `MaybePopped::Busy(value)`, so a callback that retries the pop from its own
  `Refused` cannot recurse; `maybe_pop`, whose answer is a `bool` and which carries no value,
  answers `false` there. A `pop` or `pop_with` from the callback is not vetoable and stays allowed, since it
  is how a page returns a value on a system Back (below): the page leaves at once, the scopes hear
  that pop's `Popped` after the current delivery ends (the page holds it until then), so no scope is called
  inside its own callback, and the outer `maybe_pop_with` answers `PoppedByScope` with its own value
  and the first panic. That value was never delivered: the `RouteResult` completed with the value
  the callback popped with.
- **The scope.**

```rust
pub struct PopScope<T: 'static = ()> { /* … */ }
impl PopScope {                       // T = (): the scope reads no value
    pub fn new(child: impl IntoView) -> Self;
}
impl<T: 'static> PopScope<T> {
    pub fn returning(child: impl IntoView) -> Self;   // PopScope::<Colour>::returning(child)
    pub fn can_pop(self, can_pop: bool) -> Self;
    pub fn on_pop_invoked<O: EventOutcome>(
        self,
        callback: impl Fn(&mut EventContext<'_>, PopInvoked<'_, T>) -> O + 'static,
    ) -> Self;
}
pub struct PopInvoked<'a, T> { /* outcome: PopOutcome, result: Option<&'a T> */ }
impl<'a, T> PopInvoked<'a, T> {
    pub fn outcome(&self) -> PopOutcome;
    pub fn result(&self) -> Option<&'a T>;
}
#[non_exhaustive]
pub enum PopOutcome { Popped, Refused }
```

  `PopScope::new` is the `HashMap::new` shape: an inherent constructor on the default type, so
  `PopScope::new(child).on_pop_invoked(|_ctx, pop| …)` infers `T = ()` with no annotation. A
  `PopScope<T>` with `T` other than `()` on a page that declares another type is reported when it
  mounts (`PageError::ResultType`, logged once); its veto still holds and its callback hears
  `result: None`, so a typing error never turns a veto off.
- **The route's hook changes shape.** `Route::on_pop_invoked(&mut self, did_pop: bool)` becomes
  `on_pop_invoked(&mut self, outcome: PopOutcome, result: Option<&dyn Any>)`; a modal route hands
  `result` to each `PopScope<T>`, downcast to `&T` by the type its mount checked.
- **Order.** A pop's deferred effect owns the value. With no borrow of the history held, it calls
  each scope of the leaving page with `&value`, and once the observers heard the pop it completes
  the `RouteResult` with the value, after everything else that pop owes, so a task it wakes finds
  the navigator settled. A shell that leaves with its run's last entry takes that entry's page with
  it, whose scopes hear the value before the shell's, as they hear a refusal of the shell's.
  A shell a `go` takes off with several entries takes all their pages with it, and their scopes
  hear it from the top entry down, each shell between them after the last page inside it, as the
  pages of a stack with no nest do
  (`a_go_that_takes_a_whole_run_off_tells_the_scopes_of_its_pages`). A slot of `Branches` is told as
  that shell is, whether the branched run leaves with it or stays
  (`a_go_that_takes_a_slot_off_tells_its_pages_and_its_shell`). Pages a `go` replaces are
  removed, not popped, and hear nothing; nor do those of a parked branch, which is dropped (§4).
  A route hook that panics cuts the flush, not what it owes: the next one tells the scopes and
  completes a popup's result.
  A scope that panics is contained by `FirstPanic`: the later scopes still run, the result is
  still delivered, and the first panic resumes after (ADR-0281).
- **System Back carries no value.** A page that must return one on Back vetoes it
  (`can_pop(false)`) and pops with the value from its `Refused` callback, which runs with nothing
  borrowed. Every Back of one entry reaches the scopes through §3's descent, the browser's included,
  so the callback runs once on every host.

### Consequences

- Good, because one stack is the only state: restoration, deep links, `RouterHandle::stack` and
  Back order read it, one map records which page shows which entry at every depth, and no mirror
  of a nested stack can fall behind.
- Good, because Back order is the tree's on every host, with one root per presentation: no
  registration order, no `takePriority`, no `NavigatorPopHandler` to wire, and a run's back button
  pops what Back pops.
- Good, because a guard is one typed function, decided before the commit: a redirect target is an
  `R`, a loop is an error with its chain, a panic changes nothing, a refusal with no stack to keep
  opens the floor the application named instead of an error route, and a `recheck` removes what it
  refuses whatever its redirect does.
- Good, because a result of the wrong type is refused before the edit, so no page is lost to a
  typing error and `RouteResultError` disappears.
- Good, because nesting, guards and typed results build without a change to the window contract.
- Bad, because two branches' stacks cannot both be on the flat stack, so a branched shell keeps
  parked runs, a second collection, nested as deep as the branched levels, that restoration must
  carry and check.
- Bad, because a `Nested<C>` field costs a wrapper at a push site of the outer type
  (`AppRoute::from(SettingsRoute::Privacy)`), and an `Outlet` the shell forgets, or mounts under
  another run, is reported at run time, not a compile error.
- Bad, because a variant is a value, so `push_for_result::<T>` against the variant's declared type
  is a refusal at the call, not a compile error.
- Bad, because with no focus, two local Routers side by side take Back by the last one activated,
  which a user who reads one pane while the other was touched last may not expect; a hidden
  subtree is known only through the widgets that install the hidden scope, so an application's own
  way of hiding a Router does not hide it from Back.
- Neutral, because `PopScope`, `Route::on_pop_invoked`, `Router` (its restore), `RouterHandle`,
  `PageHandle::maybe_pop_with`, `IndexedStack`, `Offstage` and `Visibility` (the hidden scope) and
  `BackParticipant` change shape, a break allowed before the first release;
  `examples/navigation.rs`, the gallery and every caller of `Router::from_stack` move with the
  change that breaks them.

### Confirmation

- §1, `crates/flui-widgets/tests/routable_derive.rs`: `nested_routable_round_trips` (property),
  `a_nested_location_parses_through_each_level`, `own_routes_rank_above_a_nest_prefix`,
  `a_child_no_match_lets_the_next_prefix_try`, `a_nested_location_allocates_only_its_values`,
  `two_nests_of_one_child_type_round_trip`, `nest_variants_of_every_shape_print_and_parse`,
  `a_hand_written_child_failures_reach_the_parent_by_kind`; `crates/flui-view/tests/route_path.rs`
  for `join_path`, `suffix_after` and `RouteSegment`;
  `routable_ui/pass/nest.rs`, `routable_ui/pass/one_child_type_under_two_nests.rs` and
  `routable_ui/fail/`: `nest_without_nested_field.rs`,
  `nest_with_two_nested_fields.rs`, `tuple_variant_that_is_not_a_nest.rs`,
  `nested_field_in_a_route_variant.rs`, `query_on_a_nest_variant.rs`,
  `returns_on_a_nest_variant.rs`, `nest_prefix_with_trailing_slash.rs`,
  `two_nest_prefixes_of_one_shape.rs`, `nested_type_not_routable.rs`,
  `one_child_type_spelled_two_ways.rs`, `a_type_of_its_own_named_nested.rs`,
  `outlet_of_a_type_that_is_not_routable.rs`, `branch_that_is_not_a_nest.rs`.
- §2, `crates/flui-widgets/tests/outlet.rs` (a module of the crate's `tests/main.rs` table):
  `a_run_shows_one_shell_on_the_outer_navigator_and_its_entries_in_the_outlet`,
  `a_deep_link_opens_the_shell_and_the_inner_pages_in_one_frame`,
  `pushing_a_value_that_continues_the_top_run_adds_an_inner_page`,
  `pushing_another_variant_starts_a_new_outer_page`, `two_runs_with_equal_bottoms_are_two_runs`,
  `popping_an_inner_page_forgets_its_entry`,
  `a_router_pop_takes_the_runs_top_entry_and_keeps_the_shell`,
  `a_router_pop_takes_a_popup_on_the_outlets_navigator_first`, `back_pops_the_run_top_entry`,
  `a_page_of_a_covered_run_does_not_pop_itself`,
  `a_push_into_a_run_dismisses_the_popups_above_its_shell`,
  `replacing_an_inner_entry_keeps_the_shell`,
  `replacing_the_top_run_with_a_value_of_the_run_below_joins_it`,
  `replacing_a_runs_bottom_entry_replaces_its_shell`,
  `a_go_that_leaves_a_run_moves_both_navigators`, `a_go_whose_page_fails_to_build_changes_nothing`,
  `a_push_into_a_run_no_outlet_placed_yet_resolves_to_its_value`,
  `a_run_left_while_its_outlet_is_mounted_starts_again_with_a_new_one`,
  `an_outlet_takes_a_new_page_function_to_its_pages`, `an_outlet_remounted_places_its_run`,
  `a_second_outlet_for_one_run_shows_nothing`, `an_outlet_under_no_shell_shows_nothing`,
  `an_outlet_of_another_child_type_shows_nothing`, `an_outlet_reports_the_line_that_made_it`.
  The shell's local history and `can_pop`: `the_runs_bottom_page_can_pop_when_back_would_pop_the_shell`,
  `each_way_back_takes_one_entry_and_the_shell_with_the_last` and
  `a_swipe_takes_one_entry_wherever_it_starts`. Popups opened from an inner page:
  `a_popup_of_a_page_in_an_outlet_covers_the_bar_of_the_shell`,
  `each_way_back_takes_the_popup_and_leaves_the_stack` and
  `an_edit_that_moves_an_entry_takes_the_popup_with_it`. A run without an
  `Outlet`: `a_shell_that_mounts_no_outlet_is_reported_once`,
  `a_covered_shell_is_asked_for_its_outlet_once_uncovered`. The levels below the first:
  `a_deep_stack_shows_one_shell_for_each_run_and_each_entry_in_the_innermost_outlet`,
  `a_back_takes_one_entry_and_the_shells_left_with_none`,
  `a_push_from_each_level_keeps_the_shells_it_shares` and
  `a_levels_handle_reads_and_edits_its_run_alone`.
- §3: `back_pops_the_innermost_entry_first` (rows: two levels, a branch, a popup open, a vetoing
  scope on the shell, a local Router in the top page, a local Router in the shell's chrome, two
  sibling local Routers with no focus, a hidden one; each row driven by the Back key, by
  `UiRuntime::handle_system_back` on `Headless` and by `NavigationOp::Pop`),
  `back_asks_a_local_router_in_the_shells_chrome`,
  `handles_back_while_a_sibling_local_router_can_pop` and
  `a_router_moved_out_of_a_page_takes_no_back_until_it_returns`
  (`crates/flui-widgets/tests/back_order.rs`);
  `back_enters_the_focused_local_router_of_two`,
  `back_without_focus_enters_the_last_activated_local_router`,
  `back_before_any_activation_enters_the_last_mounted_local_router`,
  `back_never_enters_a_local_router_kept_offstage`,
  `back_never_enters_a_local_router_visibility_hides`,
  `back_never_enters_a_local_router_in_an_unselected_tab`,
  `selecting_a_tab_activates_its_local_router`,
  `a_home_app_takes_back_through_its_root_navigator`,
  `a_home_navigator_moved_by_the_app_builder_stays_the_back_root`,
  `a_second_back_root_waits_until_the_first_leaves` (`crates/flui-widgets/tests/back_root.rs`).
  That a browser Back is asked of the window, and that a refusal moves the browser forward again,
  is held in `flui-native`, which reaches no widget:
  `the_browser_s_back_is_asked_of_the_window_that_handles_it` in Chrome,
  `multi_entry_push_back_forward_and_veto_rollback` and
  `multi_entry_reconciles_single_to_multi_and_multi_to_single_and_root_sentinel` on every host. A
  Router in a live browser is owed
  ([gaps](../gaps.md#system-back-has-not-run-on-a-device-or-in-a-browser)). The deletion of
  `register_back` is held by the compiler.
- §4, `crates/flui-widgets/tests/branches.rs`:
  `a_branch_switch_parks_the_leaving_run_and_restores_it`,
  `a_link_into_a_parked_branch_replaces_its_run`, `a_parked_entry_keeps_its_result`,
  `a_page_that_switches_the_branch_answers_with_its_value`,
  `a_push_for_result_of_a_branch_root_adds_its_own_page`, `a_parked_runs_handle_is_not_current`,
  `a_go_from_a_branch_to_another_nest_starts_its_run`,
  `a_replace_of_a_page_over_the_shell_brings_a_branch_back`,
  `a_go_takes_the_branches_from_over_a_page`, `a_run_under_a_page_keeps_its_branch`,
  `a_branch_that_a_popup_brings_back_comes_back_once`,
  `a_prefix_that_navigates_leaves_each_branch_once` (the bound on parked runs),
  `parked_runs_leave_with_their_shell`, `a_parked_branch_keeps_the_runs_parked_inside_it`,
  `runs_parked_inside_a_parked_run_leave_with_the_outer_shell`,
  `a_returning_branch_is_guarded_entry_by_entry` and `a_recheck_cuts_what_is_parked` (the results
  and the runs inside it included). With `Branches`: `a_parked_branch_keeps_its_page_state`,
  `a_branch_outlet_registers_under_its_branch_run` and `back_never_reaches_a_parked_run`. With
  `Restore::park`: `parked_runs_restore`, `parked_runs_inside_a_parked_run_restore` and
  `a_restored_parked_run_is_refused_by_kind` (rows: no branched run at `at`, no entry, mixed
  variants, the active branch, a branch parked twice; each attached by `Restore::park` and by
  `ParkedRun::park`), `a_parked_run_fits_the_runs_the_router_opens_on` and
  `a_restored_parked_run_is_cut_before_a_page_of_it_is_built`. Run starts:
  `two_runs_side_by_side_restore_as_two`, `two_runs_side_by_side_in_a_parked_run_restore_as_two`,
  `a_stack_saved_without_run_starts_opens_as_one_run`, `a_run_start_is_refused_by_kind`,
  `a_run_start_leaves_the_runs_outside_it_whole`, `a_run_start_in_a_branch_not_opened_is_dropped`,
  `the_lower_run_ends_where_the_upper_starts` and
  `a_run_starts_with_the_first_entry_the_router_opens`.
- §5, `crates/flui-widgets/tests/router_guard.rs` and its module `recheck`: `a_guard_redirect_keeps_the_edits_kind`,
  `a_refused_push_leaves_the_stack_and_answers_refused`, `a_deep_link_is_guarded_entry_by_entry`,
  `a_go_redirect_guards_each_entry_its_target_adds`,
  `a_redirect_chain_past_five_hops_is_a_loop`, `a_redirect_back_to_a_visited_location_is_a_loop_at_once`,
  `an_edit_from_inside_the_guard_is_refused`, `a_guard_panic_leaves_the_stack_and_the_router_usable`,
  `a_cold_link_and_a_restored_stack_are_guarded`, `a_refused_entry_of_a_cold_link_cuts_it_below`,
  `a_refused_cold_link_opens_the_floor`, `a_refused_restored_bottom_opens_the_floor`,
  `an_empty_restore_changes_nothing`, `a_refused_floor_leaves_no_entry_and_is_reported`,
  `a_floor_whose_guard_loops_leaves_the_router_vacant`, `recheck_of_a_looping_floor_answers_vacant`,
  `an_admitted_push_replaces_the_blank_page`, `a_refused_nest_floor_reports_no_missing_outlet`,
  `recheck_cuts_the_stack_below_the_first_refused_entry`,
  `recheck_drops_a_redirected_entry_whose_target_is_refused`,
  `recheck_drops_a_redirected_entry_whose_target_loops`,
  `recheck_of_a_refused_bottom_opens_the_floor`,
  `a_recheck_of_an_admitted_stack_moves_nothing`,
  `recheck_goes_where_the_first_entry_is_redirected`,
  `a_recheck_takes_the_pages_that_left_off_the_screen`,
  `a_recheck_cut_takes_the_popup_of_the_page_that_leaves`,
  `a_recheck_cut_takes_the_popup_of_the_page_it_comes_down_to`,
  `a_page_that_fails_as_it_leaves_leaves_no_refused_page_behind`,
  `a_popup_that_fails_as_a_recheck_dismisses_it_keeps_no_refused_entry`,
  `a_guard_that_fails_after_a_recheck_cut_leaves_the_cut_stack`,
  `a_page_pushed_as_a_recheck_dismisses_a_popup_stays`,
  `a_recheck_cut_in_a_run_takes_every_popup_of_the_page`,
  `a_page_pushed_as_the_whole_stack_leaves_stands_in_for_the_floor`,
  `a_waker_that_fails_as_the_whole_stack_leaves_keeps_no_page`,
  `a_recheck_from_the_guard_or_of_a_router_gone_is_an_error`,
  `a_runs_handle_rechecks_the_whole_stack`, `guard_map_wraps_a_child_redirect`,
  `a_redirected_push_for_result_resolves_with_the_targets_value`,
  `a_guard_that_protects_the_root_opens_the_page_it_redirects_to_alone`,
  `a_root_with_a_query_is_the_root`,
  `a_redirect_out_of_a_run_leaves_the_run`, `an_intent_the_guard_refuses_is_refused`;
  `a_redirected_push_for_result_of_another_type_resolves_to_none`.
- §6, `crates/flui-widgets/tests/router.rs`: `push_for_result_of_another_type_is_refused_before_the_push`,
  `pop_with_a_value_of_another_type_keeps_the_page`;
  `crates/flui-widgets/tests/pop_scope.rs`: `a_pop_scope_hears_the_value_the_page_pops_with`,
  `a_pop_scope_hears_the_value_its_popup_pops_with`,
  `a_scope_that_navigates_keeps_the_value_of_the_page_it_is_on`,
  `a_panicking_pop_scope_does_not_lose_the_result`,
  `a_pop_scope_of_another_result_type_is_reported_and_still_vetoes`,
  `a_waker_of_a_popups_result_may_navigate`,
  `a_pop_scope_that_fits_its_page_reports_nothing`,
  `a_shells_veto_is_heard_by_the_page_inside_it`,
  `maybe_pop_with_hands_the_value_back_when_refused`,
  `a_panicking_scope_in_a_refused_maybe_pop_with_hands_back_the_value_and_the_panic`,
  `maybe_pop_with_from_its_own_refusal_is_busy`,
  `a_scope_that_pops_during_a_refusal_answers_popped_by_scope`,
  `maybe_pop_with_delivers_the_value_when_the_page_leaves`,
  `a_page_that_is_not_asked_hands_the_value_back`;
  the example of `PopScope` (a doctest) pins that
  `PopScope::new(…).on_pop_invoked(|_, pop| pop.outcome())` compiles unannotated.
- Counted by `HeapCounts`: `perf_a_guarded_push_allocates_what_an_unguarded_one_does`
  (`crates/flui-widgets/tests/router_guard.rs`) and
  `perf_a_nested_push_allocates_no_more_than_a_flat_push` (`crates/flui-widgets/tests/outlet.rs`).

## Pros and cons of the options

### S1. One record for all four

- Good, because the issue that asks for the three features is answered by one record.
- Bad, because multi-entry history changes the window contract and an accepted ADR of the hosts,
  and its open questions (keys across page loads, the owner of the browser's position, the
  asynchronous answers of `history.go`, a browser-UI Back that cannot be cancelled) would hold the
  three features that need none of it.

### S2. Browser history in a record of its own

- Good, because nesting, the Back path, guards and typed results build on the window contract as
  it is, and the sentinel already makes a browser Back a system Back.
- Good, because the history record can be read against browser runs, with the contract readers
  it needs, without reopening this one.
- Bad, because Forward and the browser's history list wait for it.

### N1. Runs of one flat stack

- Good, because there is one owner, so restoration, the URL and Back order need no sync.
- Good, because it keeps ADR-0330 §1's "one stack, one URL" literally, and `back_stack`'s prefixes
  already produce the nested stack a deep link opens.
- Good, because Compose Navigation 3 takes the same shape for adaptive layouts: a scene reads
  several entries of one back stack at once.
- Bad, because parallel branches need parked runs (§4) beside the stack, and a shell page stands
  for several entries, which the local-history rule (§2) reconciles.

### N2. Nested Routers that own their stacks

- Good, because it is Flutter's and go_router's shape, and each level is independent.
- Bad, because the URL is composed from several owners, so a deep link and a restore each have to
  reach every level in order, and each level's copy can miss an edit.
- Bad, because Back order becomes registration order: Flutter's `BackButtonDispatcher` lets "the
  latest one that called `takePriority`" win (`router.dart:1020-1048`), a nested navigator needs a
  `NavigatorPopHandler` to hear Android Back at all (`navigator_pop_handler.dart:40`), and
  go_router keeps fixing the same class: `PopScope` not called on root routes in v13
  (flutter/flutter#140869), on branch routes before 16.0.0, Back ignored after a branch switch
  before 18.1.4, and no back button inside a `ShellRoute` (flutter/flutter#144687, open).
- Bad, because `UrlOwnerSlot::pop_back` already has this shape for local navigators, and its order
  is mount order, not tree order; §3 replaces it.

### N3. A prefix with a layout

- Good, because it is the smallest change and matches Dioxus 0.7.
- Bad, because a layout has no navigator, so pages inside a shell cannot transition while the
  shell stays, and the nested back stack has no place to live.

### N4. The back stack as application state

- Good, because the application sees and edits a plain list (Compose Navigation 3, SwiftUI
  `NavigationStack(path:)`).
- Bad, because `Router::of`, `PageHandle` and the URL owner of ADR-0330 already give FLUI that
  list as `RouterHandle::stack`, and making the application own it moves guards, Back and
  restoration into every application.

### G1. One synchronous guard, before the commit

- Good, because every edit, at every level, meets one function the application can read top to
  bottom, before any page mounts.
- Good, because each entry an edit adds is decided, the pages below a deep link's target included,
  and a redirect is a typed value applied inside the same edit.
- Good, because the frame path stays synchronous and the guard cannot see a half-applied stack.
- Bad, because a feature module's guard is called by the application's function, not registered
  by the module, and a deep link costs one call per entry it adds.

### G2. Guards per route type

- Good, because TanStack Router's `beforeLoad` runs parent first and a feature keeps its own.
- Bad, because a Rust route type cannot reach the application's state without a context type
  threaded through every `Routable`, and a nested type's guard would need its `Outlet` mounted, which
  a deep link has not done yet.

### G3. Asynchronous guards

- Good, because a check can wait for the network.
- Bad, because an edit that waits holds the stack between frames, every later edit must queue or
  cancel it, and the frame path is synchronous by rule; a waiting page and `recheck` give the same
  result with no second state machine.

### G4. A string redirect

- Bad, because a string target can name no route, which the guard's author learns at run time;
  go_router also had to repair its chained redirects (flutter/flutter#178984, fixed in
  flutter/packages#11108).

### G5. go_router's `onEnter`

- Good, because it is called once per navigation, so a deep link costs one call, and it sees the
  current and the next state (`router.dart:29-41` at `ba64ee8`).
- Bad, because it decides only the literal target: it "is evaluated exactly once per navigation,
  against the literal URI" and never sees a location a redirect reaches (`router.dart:101-117`), so
  the pages below a deep link's target are not decided.
- Bad, because its redirect is a second navigation: `Block.then` runs a callback after the block,
  deferred to a microtask so that its `go` does not re-enter the parse (`parser.dart:451-470`), and
  the chain is bounded by a count of calls with no repeat check (`parser.dart:565-585`).
- Bad, because it returns `FutureOr`, the asynchronous shape G3 rejects for the frame path.

### R1. Declared per variant, checked before the edit

- Good, because one declaration types the push, the pop, a deep-linked or restored page and its
  scopes, and a mismatch refuses before anything moves.
- Bad, because the check is at run time, at the call.

### R2. Flutter's `PopScope<T>`

- Good, because it is the counterpart.
- Bad, because Flutter keeps its entries as `PopEntry<Object?>` (`routes.dart:1980`) and calls
  each with the route's `T?` (`routes.dart:2045`), so a scope whose `T` differs fails when the pop
  runs, after the route left; Flutter's migration guide asks the author to match the route's type
  by hand or use `PopScope<Object?>`.

### R3. One destination type per result-bearing page

- Good, because `push_for_result(PickColour)` and `pop_with` would pair at compile time.
- Bad, because a route enum whose variants hold destination structs needs a second derive for the
  structs and a variant per struct, which ADR-0330 §1 rejected for route declarations; the run-time
  check of R1 runs before any edit, so the remaining risk is a refused call a test sees.

### R4. `&dyn Any`

- Bad, because every scope downcasts by hand and the issue's typed result is not delivered.

## More information

- Flutter 3.50.1 at `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7`:
  `packages/flutter/lib/src/widgets/router.dart:358` (`Router`), `:995-1017` (the root
  dispatcher asks its children latest first), `:1020-1068` (`BackButtonDispatcher.takePriority`,
  `deferTo`); `widgets/routes.dart:930-971` (`LocalHistoryRoute`: `didPop` and
  `willHandlePopInternally`), `:1910-1934` (`popGestureEnabled`), `:1980`, `:2045`
  (`PopEntry<Object?>`); `pop_scope.dart:83` (`PopScope<T>`, `onPopInvokedWithResult`);
  `navigator.dart:2749` (`Navigator.maybePop<T>`); `navigator_pop_handler.dart:40`
  (`NavigatorPopHandler`), `:102-135` (a `PopScope` that vetoes while the subtree can pop and
  calls the application's `onPop`); `indexed_stack.dart:91-110` (each unselected child under a
  `_VisibilityScope`); `material/dialog.dart:1620-1628` (`showDialog`, `useRootNavigator`).
- Android: `OnBackPressedDispatcher`, callbacks called "in reverse order in which they were added",
  a lifecycle-aware callback enabled only while its owner is at least `STARTED`
  (<https://developer.android.com/reference/androidx/activity/OnBackPressedDispatcher>); one primary
  navigation fragment per layer, set by `setPrimaryNavigationFragment`, the innermost layer taking
  Back first ("Special considerations for child and sibling fragments",
  <https://developer.android.com/guide/fragments/fragmentmanager>).
- go_router in `flutter/packages`, `packages/go_router/lib/src/`: at
  `ba64ee8b5b9241f264d68464b59d0a82a8e1446f` (18.2.0), `router.dart:29-41` (`OnEnter`),
  `:101-117` (evaluated once, against the literal URI), `parser.dart:121-144` (a block with no
  prior route), `:451-470` (`Block.then` in a microtask), `:565-585` (the `onEnter` count),
  `configuration.dart:598-614` (`_addRedirect`: a repeat, then `redirectLimit`),
  `misc/errors.dart:35` (`BlockedInitialNavigationException`); at
  `2fb88d6ce7f2738911bbcf9a0412df3258ad0187` (17.0.1), `parser.dart:163-188`; at
  `9ec29b6d23e79e8cb83a29ad29311c903d7cd07d` (16.3.0), `parser.dart:160-178`. Its changelog
  (<https://pub.dev/packages/go_router/changelog>): the redirect limit (2.1.0), `PopScope` on root
  routes (14.6.1), `PopScope.onPopInvokedWithResult` in branch routes (16.0.0), `onEnter`
  (16.3.0), the stack lost by a block (fixed in 17.0.1), `BlockedInitialNavigationException`
  (17.4.0), Back after a branch switch (18.1.4). Issues:
  <https://github.com/flutter/flutter/issues/140869>, <https://github.com/flutter/flutter/issues/144687>,
  <https://github.com/flutter/flutter/issues/178984>.
- Flutter's `PopScope` migration: <https://docs.flutter.dev/release/breaking-changes/popscope-with-result>.
- TanStack Router, authenticated routes and `beforeLoad`:
  <https://tanstack.com/router/latest/docs/framework/react/guide/authenticated-routes>.
- Compose Navigation 3: <https://developer.android.com/guide/navigation/navigation-3>.
- SwiftUI `NavigationStack(path:)`: <https://developer.apple.com/documentation/swiftui/navigationstack>.
- Dioxus 0.7 `#[nest]`: <https://dioxuslabs.com/learn/0.7/essentials/router/routes>; Leptos
  `ProtectedRoute` (leptos_router 0.8.17):
  <https://docs.rs/leptos_router/latest/leptos_router/components/fn.ProtectedRoute.html>.

The order of building, one pull request each, each with its tests and the records it rewrites:

1. `#[nest]` and `Nested<C>` in the derive, the per-variant `Nest` markers and `NestSite`,
   `RoutePathRef` and `RouteSegment`, the round trip and the compile-time rejections; no runtime
   change.
2. Runs: `EntryKey`, `RunKey` and `RunPath`, the Router's `pages` and `runs` maps, `RunScope`,
   `Outlet` (a page function, no route value), the erased `RouterHandle` core with each nested
   handle's run edits and `RouterError::NotCurrent`, the shell's local-history rule at every level,
   `can_pop` on a run, popups from an Outlet on the outer navigator; and §3: the Back root
   (`register_back_root`, `BackRootRegistration`, the root rule for a navigator built under no
   page), the descent with its candidates, activation stamps and the hidden scope that
   `IndexedStack`, `Visibility` and `Offstage` install, deleting `BackParticipant`'s list,
   `register_back` and `BackRegistration`, with the wasm rows of
   `crates/flui-native/tests/wasm32/history_back.rs`. It rewrites `crates/flui-view/ARCHITECTURE.md`
   ("A presentation's URL owner is a slot below the catalog") and
   `crates/flui-widgets/ARCHITECTURE.md` ("A Router never pops or removes its last page", for the
   nested handle), and adds the nested test names to the evidence of the `system-back-and-history`
   row of `crates/flui-native/platform-parity.toml` and to the Web bullet of `docs/gaps.md`
   ("System back has not run on a device or in a browser").
3. Guards: `Router::guard`, `Guard::map`, the floor kept apart from the stack the Router opens
   with, `Restore` and `Router::restore` in place of `Router::from_stack` and
   `RouterError::EmptyStack`, the vacant Router, `recheck` and `Recheck`, the new `RouterError` and
   `NavigationRefused` variants. It moves every caller of `from_stack`
   (`crates/flui-widgets/tests/router.rs`, `crates/flui-material/tests/app_bar.rs`,
   `tests/fixtures/acceptance_app/app.rs`, `RouterHandle::stack`'s doc in
   `crates/flui-widgets/src/router/handle.rs`) and rewrites the records that
   teach it.
4. Typed results: `returns`, `ResultType`, the refusals before the edit, `maybe_pop_with` with
   `RefusedPop`, `PoppedByScope`, `NotAsked` and `Busy`, the delivering mark, `PopScope<T>`,
   `Route::on_pop_invoked`'s new shape, and the deletion of `RouteResultError`. It rewrites
   `crates/flui-widgets/ARCHITECTURE.md` ("A Router page's result is typed, owner-local and always
   delivered", which states the `TypeMismatch` after the pop).
5. Branches: `#[nest(…, branches)]`, parked runs, `Branches` with its slots under `RunScope` and
   the hidden scope, `ParkedRun` with the runs parked inside it, `Restore::park`, `ParkedRun::park`,
   `ParkedRunError`, `Restore::start_run` and `RouterHandle::save`.

Revisit the choice of R1 over R3 if a refused `push_for_result` reaches an application's users
rather than its tests, and §3's activation order if an application with two local Routers side by
side needs to name the one that takes Back, as Android's `setPrimaryNavigationFragment` names it.
