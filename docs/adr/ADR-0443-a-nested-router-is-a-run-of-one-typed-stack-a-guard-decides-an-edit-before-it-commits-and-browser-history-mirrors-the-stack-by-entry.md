# ADR-0443: A nested router is a run of one typed stack, a guard decides an edit before it commits, and browser history mirrors the stack by entry

- **Status:** Proposed (2026-12-14)
- **Date:** 2026-12-14
- **Related:** [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (the
  typed Router this extends; the sections it would replace are named under "Decision"),
  [ADR-0262](ADR-0262-persisted-documents-over-a-byte-storage-capability.md) §6 (the stack an
  application restores), [ADR-0255](ADR-0255-mobile-and-web-hosts.md) and
  [ADR-0254](ADR-0254-window-contract.md) §4 (system Back reaches the window's handler),
  [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) and
  [ADR-0281](ADR-0281-a-destructor-that-panics-during-an-unwind-aborts-as-in-std.md) (user code
  runs after the commit, the first panic is kept),
  [ADR-0313](ADR-0313-a-generational-slot-never-mints-an-id-twice.md) (identities come from a mint),
  [ADR-0083](ADR-0083-one-frame-transaction-in-flui-runtime.md) (the runtime names no catalog type),
  [ADR-0074](ADR-0074-realm-scoped-signals.md) §5.2 (`build` drives nothing),
  [ADR-0325](ADR-0325-a-context-is-bound-as-ctx-and-a-description-builder-has-no-with.md) (builder
  names), [ADR-0329](ADR-0329-a-public-enum-is-open-unless-its-closure-is-a-decision.md) (open enums)
- **Sources:** `flutter/flutter@ae9b586f34a8443573f82ef57c3bf914a908cbf7` (tag 3.50.1), go_router
  18.2.0 and its changelog, the issues and documents listed under "More information"

## Context and problem statement

ADR-0330 made navigation one typed `Router<R>` whose stack of `R` values is the location, reached
from the build context. Its gaps entry lists what is not built: `#[nest]` (§1), guards and web
history. One leftover of the closed navigator issue joins them: a `PopScope` hears a pop only as a
`bool`.

| Fact on `main` | Where |
|:--|:--|
| The derive rejects a tuple variant and names `#[nest]` as not built | `crates/flui-macros/src/derive/routable.rs:262` |
| A Router inside a page registers no URL; its stack is local to that page | `url_slot`, `crates/flui-widgets/src/router/router.rs:399` |
| System Back tries nested navigators in the reverse order they registered, then the URL owner | `UrlOwnerSlot::pop_back`, `crates/flui-view/src/navigation/url_owner.rs` |
| The web keeps one sentinel entry above a base entry: Back is intercepted, Forward restores nothing, the history list shows one entry | `SingleEntryHistory`, `crates/flui-native/src/window/web_history.rs` |
| `pop_with` of a value of another type pops the page, then the awaiting caller gets `RouteResultError::TypeMismatch` | `RouterHandle::pop_with`, `crates/flui-widgets/src/router/handle.rs:198` |
| `PopScope::on_pop_invoked` receives `(ctx, did_pop: bool)` and no value | `crates/flui-widgets/src/navigator/pop_scope.rs` |
| No edit runs application code before it commits; `on_unknown` is the only hook | `RouterUrlOwner::navigate`, `router.rs` |

Four questions follow. Where does a nested router's stack live, so that the outermost Router stays
the presentation's only `UrlOwner` and Back, deep links, restoration and the browser agree? Where
does a guard run, what may it touch, and what does a caller get when it redirects or refuses? How
does the browser's session history follow the stack in both directions? How does a `PopScope`
receive the pop's typed value?

## Targets

| Target | Bar | Held by |
|--------|-----|---------|
| Parse a location three `#[nest]` levels deep | no heap allocation beyond the route value's own fields: 0 for a location of unit variants, against 1 `RoutePath` per level for a child parsed from a copied suffix | `a_nested_location_allocates_only_its_values` (`crates/flui-widgets/tests/routable_derive.rs`, `CountingAllocator`) |
| The nested round trip | `from_path(&r.to_path()) == Ok(r)` for 10 000 generated values over two nest levels, a prefix parameter and query fields | `nested_routable_round_trips` |
| Guard cost | one guard call per entry an edit adds, plus one per redirect hop; an allowed push allocates exactly what the same push allocates with no guard | `a_deep_link_is_guarded_entry_by_entry` (counts calls), `perf_a_guarded_push_allocates_what_an_unguarded_one_does` (`tests/perf/navigation.rs`, `Baselines::hold`) |
| Redirect bound | at most 5 hops (go_router's default `redirectLimit`); a location the chain already visited is a loop at its first repeat; the stack unchanged either way | `a_redirect_chain_past_five_hops_is_a_loop`, `a_redirect_back_to_a_visited_location_is_a_loop_at_once` |
| Back order | one Back removes exactly one entry of the flat stack, the innermost page first, in every row: two levels, a branch, a popup open, a vetoing scope on the shell | `back_pops_the_innermost_entry_first` (a table, `crates/flui-widgets/tests/nested_router.rs`) |
| History writes | a push writes 1 entry, a pop moves 1 entry back, a replace rewrites 1 entry; a report of an unchanged stack makes 0 DOM calls and 0 allocations | `stack_history_writes_one_entry_per_edit`, `stack_history_writes_nothing_for_an_unchanged_stack` (`flui-native`), `an_unchanged_stack_reports_nothing` (`flui-runtime`) |
| The URL round trip on the web | a push is in `location.pathname` before the next frame; browser Back returns to the page below with its element and state kept, and browser Forward pushes the page again through the guard | `web_browser_back_pops_to_the_entry_below`, `web_browser_forward_pushes_the_entry_again_through_the_guard` (`crates/flui-native/tests/wasm32/history_stack.rs`) |
| A vetoed browser Back | 0 history entries lost, the URL unchanged, each scope of the top page hears `Refused` once; cancelled before commit with the Navigation API, restored after it with `popstate` | `web_a_vetoed_back_is_cancelled_before_it_commits`, `web_popstate_restores_the_entry_after_a_vetoed_back` |
| Typed results | a value of the wrong type is refused before any edit: 0 pages pushed or popped | `push_for_result_of_another_type_is_refused_before_the_push`, `pop_with_a_value_of_another_type_keeps_the_page` |
| The API an application writes | a nested level is one `#[nest]` attribute, one `Nested<C>` field and one `Outlet::new(nested, pages)`; no string location outside the attributes, no navigator key; an `Outlet` built from anything but a `Nested<C>` does not compile | trybuild `routable_ui/fail/outlet_from_a_route_value.rs`; `examples/navigation.rs` |

## Decision drivers

- one owner for navigation state: a second stack that mirrors the first is the copy that misses
  its source ("Recurring defects": copies of state, state spread over several records);
- the outermost Router stays the presentation's `UrlOwner` (ADR-0330 §2, §5), and every page,
  nested or not, has a path;
- Back, the Back key, a browser Back and a `Pop` intent remove the same entry, in the same order,
  on every host, headless included;
- the frame path is synchronous: a guard runs inside an edit, with no `async`;
- user code (a guard, a `PopScope` callback, a waker) runs with no borrow held, and a panic in it
  leaves the router usable and loses no result (ADR-0287, ADR-0281);
- untrusted input (a URL, a history entry from another session) is parsed by the route type, and
  every loop it can start is bounded;
- a wrong pairing (an outlet of a type its parent does not nest, a result of another type) fails
  to compile where the type can say so, and is refused before any edit where only a value can;
- the runtime and `flui-platform` name no widget-catalog type (ADR-0083).

## Considered options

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

Web history:

- **W1.** One browser entry per stack entry, keyed: written with `pushState`/`replaceState`,
  read through the Navigation API's cancellable `navigate` event where the browser has it and
  through `popstate` where it does not.
- **W2.** The Navigation API alone.
- **W3.** `pushState`/`popstate` with browser Back read as a new location (Flutter's
  `PlatformRouteInformationProvider`).
- **W4.** The single-entry sentinel kept.

Pop results:

- **R1.** The result type is declared on the variant, checked before the edit, and a `PopScope<T>`
  receives `&T`.
- **R2.** Flutter's `PopScope<T>`, with a checked downcast when the callback runs.
- **R3.** One destination type per page that returns a value, pairing push and pop at compile time.
- **R4.** The scope receives `&dyn Any`.

## Decision

Chosen: N1, G1, W1 and R1. Every navigation state lives in the outermost Router's one stack of `R`,
every view of it (a shell's navigator, the browser's history, a `PopScope`'s callback) is derived
from that stack, and every check that a type cannot make runs before the stack changes.

Once accepted, this record would supersede, of ADR-0330: the "Nesting" bullet of §1
(`Settings(SettingsRoute)` becomes `Settings(Nested<SettingsRoute>)`, and the bullet's "one stack,
one URL" is kept and given its runtime shape here); the clause of §2 that parses a location the
browser's history moves to as a new navigation (a move to a known entry becomes a pop); and the
clauses of §3 on a result of another type (`RouteResultError::TypeMismatch` after the pop becomes
a refusal before it) and on `PopScope`. The guard sketched in ADR-0330's "More information"
(`Guard::{Allow, Redirect(R), Deny}`) is decided here as `Guard::{Allow, Redirect(R), Refuse}`,
the word the rest of the navigation API uses (`NavigationRefused`, `OpenUrlRefused`).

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
  `into_inner`, `Deref<Target = C>`, `Clone`, `PartialEq`, `Debug`. It is the only field type that
  marks the child, so a `#[nest]` variant names its child by type, not by an attribute, and an
  `Outlet` (§2) can only be built from a value the derive placed in a nest.
- **Printing.** `to_path` prints the prefix with its parameters filled and joins the child's path;
  a child at `/` prints the prefix alone (`/settings`). The query is the child's: the innermost
  route reads and prints it.
- **Parsing.** `from_path` tries the variant's own `#[route]` patterns first, by the specificity
  ADR-0330 §1 gives, then the `#[nest]` prefixes, more segments first and a literal above a
  parameter. A prefix that matches hands the rest of the path, with the query, to `C`. A child's
  `NoMatch` lets the next candidate try; the first `Param` failure is kept. The child reads a
  borrowed view of the suffix (`RoutePath::suffix_after(segments) -> RoutePathRef<'_>`, a `&str`
  slice of the same buffer), through a `#[doc(hidden)]` `Routable::__from_ref` the derive
  implements and the default of which copies the suffix for a hand-written impl. So a nested parse
  allocates what the values need and nothing per level.
- **The round trip** of ADR-0330 §1 holds through every level, with the same qualification: a
  value whose printed path a pattern tried before its own also matches parses as that pattern's
  value.
- **Back stack.** `Routable::back_stack` keeps its default: every prefix that parses, root first.
  `/settings/privacy` opens `[Home, Settings(Index), Settings(Privacy)]`, which is one flat stack
  (§2).
- **Generated items.** Per nest variant, `#[doc(hidden)] impl __derive::Nest<C> for R` with
  `child(&self) -> Option<&C>`, `with_child(&self, child: C) -> Option<Self>` (same variant, same
  prefix parameters) and `prefix(&self) -> Option<RoutePathRef<'_>>`; and `impl From<C> for R`
  when exactly one nest variant holds `Nested<C>` and it has no prefix parameter, so a widget
  writes `AppRoute::from(SettingsRoute::Privacy)`. `result_type` (§6) delegates to the child.
- **Compile-time rejections**, each with a `routable_ui/fail/` case: `#[nest]` on a variant without
  exactly one `Nested<_>` field; a `Nested<_>` field in a `#[route]` variant; `#[query]` or
  `returns` on a nest variant; a prefix that ends in `/` other than `/` itself; a prefix parameter
  without its field; two nest prefixes of the same shape; a `Nested<C>` whose `C` is not
  `Routable` (a bound on the generated impl, reported on the field).

### §2. A nested router is a run of the outer stack, shown by an `Outlet`

The outermost `Router<R>` owns the only stack: a `Vec<R>`, bottom to top, exactly as ADR-0330 §2
states. A **run** is a maximal sequence of consecutive entries that are the same `#[nest]` variant
with the same printed prefix; runs nest as the types do. The outer Router places one page per
entry that is not in a run and one page per run, built from the run's bottom entry; the page's
view places an `Outlet`, which shows the run's children on a navigator of its own.

```rust
Router::new(AppRoute::Home, |route: &AppRoute, ctx| match route {
    AppRoute::Home => home(ctx),
    AppRoute::Login { .. } => login(ctx),
    AppRoute::Settings(nested) => SettingsShell::new(
        Outlet::new(nested, |page: &SettingsRoute, ctx| settings_page(page, ctx)),
    ).boxed(),
    AppRoute::Org { route, .. } => Outlet::new(route, org_page).boxed(),
})
```

```rust
impl<C: Routable> Outlet<C> {
    pub fn new(
        nested: &Nested<C>,
        page: impl Fn(&C, &dyn BuildContext) -> BoxedView + 'static,
    ) -> Self;
    pub fn transitions(self, transitions: impl Fn(/* as Router::transitions */) + 'static) -> Self;
    pub fn transition_duration(self, duration: Duration) -> Self;
}
```

- **One state, two views.** The `Outlet` holds no stack. It registers with the outer Router's
  shared state under its run's bottom entry, seeds one page per run entry when it mounts (a deep
  link opens the shell and its inner pages in one frame), and the outer Router's edit tells it of
  each change to its run. Restoration (ADR-0262 §6) is unchanged: `RouterHandle::stack` and
  `Router::from_stack` carry the flat `Vec<R>`, nested entries included.
- **A handle per level.** Under an `Outlet<C>`, `Router::<C>::of(ctx)` answers a `RouterHandle<C>`
  over the run: `push(c)` pushes `bottom.with_child(c)`; `replace` replaces the run's top; `pop`
  pops the run's top and answers `Ok(false)` at its last entry, as a Router never pops its last
  page; `go(location)` sets the run to `C::back_stack(location)`; `stack`, `current` and `location`
  read the children and the child's path. `RouterHandle<R>` keeps one shape over an erased core
  (`Rc<dyn StackCore<R>>`), so the outer and nested handles are one type per route type. Every
  edit, at any level, is one edit of the outer Router: one `Editing` count, one guard pass (§4),
  one announcement, one history report (§5).
- **An outer edit that continues the top run extends it.** Pushing `AppRoute::Settings(..)` while
  the top is a `Settings` run pushes an inner page; the shell stays.
- **Back.** Back, the Back key, a `NavigationOp::Pop` and a browser Back (§5) all pop the top entry
  of the flat stack: the innermost page first, and the shell with the last entry of its run. The
  pop consults the `PopScope`s of every page that would leave (the inner page and, at the run's
  last entry, the shell); one veto refuses it, and every scope consulted hears `Refused`. An inner
  navigator's `BackIntent` and iOS edge swipe pop through the Router, not around it. The Outlet's
  navigator is not a `BackParticipant`, so no order of registration decides which stack hears Back.
- **Failure paths.** A run whose page mounts no `Outlet` by the end of its first frame is reported
  once (`tracing::error!`, naming the variant), and its entries stay on the stack; a second
  `Outlet` for one run shows nothing and is reported. An `Outlet` that unmounts while its run is on
  the stack (the shell rebuilt without it) leaves the entries to the next `Outlet` that registers
  for the run, which seeds them.
- **A local Router stays.** A `Router<S>` built with `Router::new` inside a page is still the
  URL-less local flow of ADR-0330 §2 (a wizard), with its own stack and guard. The two are told
  apart by their constructors: an `Outlet` takes a `Nested<C>` and owns nothing; a `Router` takes
  an initial value and owns its stack.

### §3. Branches keep the runs of the tabs not shown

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
  implements `__derive::Branched` only then, and the parent's derive bounds the field on it, so a
  branch that is not a nest does not compile.
- Inside a branched run one branch is active. An edit that puts an entry of another branch on top
  of the run switches: the leaving branch's entries move to the Router's parked runs (one owner,
  keyed by the branch's prefix), and the target branch's parked run comes back when the edit's
  target is the branch root (a tab tap: `go("/search")`), or is replaced by the edit's stack when
  it names a deeper location (a link into the branch). This is go_router's
  `StatefulShellRoute.goBranch` with `initialLocation: false`. The entries of a parked run that comes back are entries the edit adds, so the guard (§4) runs on each of them.
- `Branches::new(nested: &Nested<TabRoute>, page: impl Fn(&TabRoute, &dyn BuildContext) -> BoxedView)`
  keeps one child per visited branch mounted, offstage for the parked ones, so a tab keeps its
  scroll and state. A parked run is never on the flat stack, so Back never reaches it.
- Restoration carries the parked runs: `RouterHandle::parked() -> Vec<Vec<R>>` and
  `Router::parked(self, runs: Vec<Vec<R>>)`.

### §4. A guard decides an edit before it commits

```rust
impl<R: Routable> Router<R> {
    pub fn guard(self, guard: impl Fn(&Navigation<'_, R>) -> Guard<R> + 'static) -> Self;
}
impl<R: Routable> RouterHandle<R> {
    /// Run the guard over the stack again, after the state it reads changed (a sign-out).
    pub fn recheck(&self) -> Result<(), RouterError>;
}

pub struct Navigation<'a, R> { /* from: Option<&'a R>, to: &'a R, cause: NavigationCause */ }
impl<'a, R> Navigation<'a, R> {
    pub fn from(&self) -> Option<&'a R>;
    pub fn to(&self) -> &'a R;
    pub fn cause(&self) -> NavigationCause;
}
#[non_exhaustive]
pub enum NavigationCause { Push, Replace, Go, Link, History, Restore, Recheck }
#[non_exhaustive]
pub enum Guard<R> { Allow, Redirect(R), Refuse }

// added to RouterError and, for intents, to NavigationRefused
RouterError::Refused { to: RoutePath }
RouterError::RedirectLoop { chain: Vec<RoutePath> }
RouterError::InGuard
NavigationRefused::Refused(RoutePath)
NavigationRefused::RedirectLoop(Vec<RoutePath>)
```

- **One guard, on the stack's owner.** Only the outermost Router (and a local Router, for its own
  stack) takes a guard. A nested level is guarded by the outer function, which delegates by
  `match`: `AppRoute::Settings(s) => settings::guard(s).map(AppRoute::from)`, with
  `Guard::map`. The guard exists before any page mounts, so a cold link, a restored stack and an
  entry of a run whose `Outlet` is not mounted yet are all guarded.
- **What it runs on.** Every entry an edit adds, bottom to top: a push's or replace's value, each
  entry of a `go`'s, a link's or a restored stack that the current stack does not share, and a
  browser Forward (§5). A pop adds nothing and is the `PopScope`'s to refuse. `recheck` runs it
  over the whole stack, bottom to top.
- **What it decides.** `Allow` admits the entry. `Redirect(target)` restarts the edit at `target`
  with the same kind (a push pushes the target, so Back returns where the user was; a `go`, a link
  or a restore goes to the target's back stack) and counts a hop. `Refuse` refuses the edit:
  `RouterError::Refused` or `NavigationRefused::Refused`, the stack unchanged. Under `recheck`, the
  stack is cut below the first refused entry (the pages above leave with it) and a redirect goes
  to its target; a refused bottom entry keeps the stack and reports `Refused`, since a Router
  never empties.
- **Loops.** A chain of more than 5 redirects, or one that reaches a location it already visited,
  is `RedirectLoop` with the chain; nothing is applied. This bounds the loop go_router bounds with
  `redirectLimit` and finds the cycle at its first repeat instead of at the limit.
- **Decide, then commit.** The guard runs before the stack, the navigator or the history is
  touched. It receives `Rc` clones of the entries (`RouterEntry::route` is already an `Rc<R>`), so
  no borrow of the stack is held while it runs. An edit made from inside the guard is refused with
  `RouterError::InGuard` (an intent with `Busy`). A guard that panics leaves the stack, the pages
  and the history as they were, the `Editing` count is released by its guard on the unwind, no
  `RouteResult` was created, and the panic reaches the caller of the edit.
- **Synchronous.** A check that needs the network is not a guard: the application redirects to a
  page that waits and calls `recheck` or `go` when the answer arrives. Leptos's `ProtectedRoute`
  expresses the same wait as `condition() -> None`.
- **Results across a redirect.** A `push_for_result::<T>` redirected to a route that declares
  another result type (§6) resolves to `None` when the target leaves; one redirected to a route of
  the same type resolves to the target's value.

### §5. Browser history mirrors the stack, entry by entry

- **Entry keys.** Each entry of a URL owner's stack carries an `EntryKey` (`flui_view::navigation`,
  a `NonZeroU64` newtype) minted by an `IdMint<EntryKey>` the presentation's `UrlOwnerSlot` owns,
  so two Routers that own one presentation's URL in turn never reuse a key. A local Router mints
  none.
- **What the URL owner reports.** `UrlOwner` gains `fn generation(&self) -> u64`, bumped by every
  committed edit, and `fn entries(&self, out: &mut Vec<LocationEntry>)`, where
  `LocationEntry { key: EntryKey, path: RoutePath, popups: u8 }` lists the flat stack bottom to
  top; `popups` counts the popups open on the top page. `SystemNavigationState`
  (`flui-platform`) gains `entries: Vec<HistoryEntry { key: u64, path: String, popup: bool }>`
  and `vetoes_back: bool` (the top page's `PopScope`s refuse a Back). The coalescer of
  `flui-runtime` compares `handles_back`, `vetoes_back` and the generation, and builds the entries
  only when one changed, so an unchanged stack costs no allocation. Android and iOS read
  `handles_back` as before.
- **Inbound.** `NavigationOp` gains `Traverse { key: EntryKey, path: RoutePath }`. A key on the
  stack below the top is a pop down to it, each page honouring its `PopScope`; the first veto stops
  there and the history is reconciled to the stack that remains. A key the stack does not hold and
  the host knows is ahead of the current entry (Forward) is a `Push(path)`, guarded. Any other key
  (an entry of an earlier session, after a reload) is a `Go(path)`, guarded. A move from a popup's entry to its page's entry pops the popup alone.
- **The web host.** `SingleEntryHistory` is replaced by `StackHistory`, a pure state machine in
  `crates/flui-native/src/window/web_history.rs` that turns two consecutive reports into commands:
  `Push { key, url }`, `Replace { key, url }`, and `Traverse { delta }` to the deepest shared key,
  queued so that a push waits for the traversal before it to land (the race of a `pushState` after
  `history.go(-n)` that has not committed). Writes use `history.pushState` and `replaceState`,
  which every browser has and which the Navigation API also records. Reads use the Navigation
  API's `navigate` event where `window.navigation` exists: a `traverse` whose destination carries a
  key of the stack and lands below the top is cancelled with `preventDefault()` while
  `vetoes_back` holds and the event is `cancelable`, and is otherwise dispatched as a `Traverse`.
  Without the Navigation API, `popstate` dispatches the same `Traverse` after the browser moved,
  and a vetoed one is restored by pushing the entries the browser left. Each popup open on the top
  page adds one entry with the page's URL, so a browser Back closes the popup alone, as Android's
  Back does. The navigate events the host's own writes fire are ignored, since they fire inside
  the write.
- **The mirror's freshness.** `vetoes_back` is a copy of `PopScope` state, refreshed by the same
  coalescer after every frame and every edit. A `PopScope` changes its `can_pop` only in a build,
  which a frame ends, so the copy is current whenever the browser can deliver an event. A stale
  copy loses no correctness: the `Traverse` is still dispatched, the Router still refuses, and the
  `popstate` path restores the entry.
- **URLs.** The path strategy stays: the host writes the route path as the URL's path, and the
  server serves the application for every path. A URL fragment stays out of `RoutePath`.

### §6. A pop's result is typed by its variant, and `PopScope<T>` receives it

- **Declared on the variant.** `#[route("/colour", returns = Colour)]` declares the type a page
  of that variant returns; a variant that declares none returns `()`. The derive implements
  `Routable::result_type(&self) -> ResultType` (`ResultType { id: TypeId, name: &'static str }`,
  `ResultType::of::<T>()`), delegating through `#[nest]`; a hand-written impl answers `()` by
  default. A `PopupRoute<T>`'s type is its `T`.
- **Checked before the edit.** `RouterHandle::push_for_result::<T>(route)` refuses a `T` other than
  `route.result_type()` with `RouterError::ResultType { declared, asked }` and pushes nothing.
  `RouterHandle::pop_with::<T>` and `PageHandle::pop_with::<T>` refuse a `T` other than the top
  page's type with `ResultType` and pop nothing. Since a mismatch can no longer reach a
  `RouteResult`, `RouteResultError` is deleted and `RouteResult<T>` resolves to `Option<T>`.
- **A pop that may be refused hands its value back.**
  `PageHandle::maybe_pop_with::<T>(value) -> Result<MaybePopped<T>, PageError>`, with
  `MaybePopped::{Popped, Refused(T)}`: a `PopScope` veto returns the value to the caller, which
  can ask the user and pop with it again.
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
- **Order.** A pop's deferred effect owns the value. With no borrow of the history held, it calls
  each scope of the leaving page with `&value`, then completes the `RouteResult` with the value.
  A scope that panics is contained by `FirstPanic`: the later scopes still run, the result is
  still delivered, and the first panic resumes after (ADR-0281). A refused `maybe_pop_with` lends
  the value to the scopes the same way before it returns it to the caller.
- **System Back carries no value.** A page that must return one on Back vetoes it
  (`can_pop(false)`) and pops with the value from its `Refused` callback, which runs with nothing
  borrowed.

### Consequences

- Good, because one stack is the only state: restoration, deep links, `RouterHandle::stack`, Back
  order and browser history read it, and no mirror of a nested stack can fall behind.
- Good, because Back order is the stack's order on every host: no registration order, no
  `takePriority`, no `NavigatorPopHandler` to wire.
- Good, because a browser Back to a known entry is a pop: the page below keeps its state, its
  `PopScope` can veto it before it commits where the Navigation API exists, and an awaiting
  `push_for_result` resolves.
- Good, because a guard is one typed function, decided before the commit: a redirect target is an
  `R`, a loop is an error with its chain, and a panic changes nothing.
- Good, because a result of the wrong type is refused before the edit, so no page is lost to a
  typing error and `RouteResultError` disappears.
- Bad, because two branches' stacks cannot both be on the flat stack, so a branched shell keeps
  parked runs, a second collection restoration must carry.
- Bad, because a `Nested<C>` field costs a wrapper at a push site of the outer type
  (`AppRoute::from(SettingsRoute::Privacy)`), and an `Outlet` the shell forgets is a run reported
  at run time, not a compile error.
- Bad, because a variant is a value, so `push_for_result::<T>` against the variant's declared type
  is a refusal at the call, not a compile error.
- Bad, because the web host keeps two read paths (`navigate` and `popstate`) until the Navigation
  API is widely available, which web-features projects for 2028-07-13.
- Neutral, because a `PopScope`, `Router`, `RouterHandle` and `UrlOwner` change shape, a break
  allowed before the first release; `examples/navigation.rs` and the gallery move with the change
  that breaks them.

### Confirmation

- §1, `crates/flui-widgets/tests/routable_derive.rs`: `nested_routable_round_trips` (property),
  `a_nested_location_parses_through_each_level`, `own_routes_rank_above_a_nest_prefix`,
  `a_child_no_match_lets_the_next_prefix_try`, `a_nested_location_allocates_only_its_values`;
  `routable_ui/pass/nest.rs` and `routable_ui/fail/`: `nest_without_nested_field.rs`,
  `nest_with_two_nested_fields.rs`, `nested_field_in_a_route_variant.rs`,
  `query_on_a_nest_variant.rs`, `returns_on_a_nest_variant.rs`, `nest_prefix_with_trailing_slash.rs`,
  `two_nest_prefixes_of_one_shape.rs`, `nested_type_not_routable.rs`, `outlet_from_a_route_value.rs`,
  `branch_that_is_not_a_nest.rs`.
- §2, `crates/flui-widgets/tests/nested_router.rs` (a module of the crate's `tests/main.rs`
  table): `a_deep_link_opens_the_shell_and_its_inner_stack`,
  `a_push_inside_a_run_moves_only_the_outlets_navigator`, `an_outer_push_that_continues_the_run_extends_it`,
  `back_pops_the_innermost_entry_first` (rows: two levels, a branch, a popup open, a vetoing
  scope on the shell), `the_last_entry_of_a_run_leaves_with_its_shell`,
  `a_nested_handle_never_pops_its_runs_last_page`, `the_location_is_the_flat_top_through_every_level`,
  `a_run_without_an_outlet_is_reported`, `a_second_outlet_for_a_run_is_reported`,
  `an_outlet_remounted_seeds_its_run`, `from_stack_restores_nested_entries`.
- §3: `a_branch_switch_parks_the_leaving_run_and_restores_it`,
  `a_link_into_a_parked_branch_replaces_its_run`, `a_parked_branch_keeps_its_page_state`,
  `back_never_reaches_a_parked_run`, `parked_runs_restore`.
- §4, `crates/flui-widgets/tests/router_guard.rs`: `a_guard_redirect_keeps_the_edits_kind`,
  `a_refused_push_leaves_the_stack_and_answers_refused`, `a_deep_link_is_guarded_entry_by_entry`,
  `a_redirect_chain_past_five_hops_is_a_loop`, `a_redirect_back_to_a_visited_location_is_a_loop_at_once`,
  `an_edit_from_inside_the_guard_is_refused`, `a_guard_panic_leaves_the_stack_and_the_router_usable`,
  `recheck_cuts_the_stack_below_the_first_refused_entry`, `a_cold_link_and_a_restored_stack_are_guarded`,
  `a_redirected_push_for_result_of_another_type_resolves_to_none`; in `url_owner.rs`,
  `an_intent_the_guard_refuses_is_refused`.
- §5: `flui-native`'s `stack_history_writes_one_entry_per_edit`,
  `stack_history_maps_a_known_key_below_the_top_to_a_traverse`,
  `stack_history_queues_a_push_behind_a_traversal`, `stack_history_restores_after_a_vetoed_traverse`,
  `stack_history_writes_nothing_for_an_unchanged_stack`, `a_popup_adds_one_entry_with_its_pages_url`;
  `flui-runtime`'s `an_unchanged_stack_reports_nothing`; `crates/flui-widgets/tests/url_owner.rs`:
  `a_traverse_to_a_key_below_pops_to_it`, `a_traverse_stops_at_the_first_veto`,
  `an_unknown_key_opens_its_path_as_a_go`, `entry_keys_are_not_reused_when_the_owner_changes`;
  `wasm-bindgen-test` in `crates/flui-native/tests/wasm32/history_stack.rs`, on Node with the
  history and navigation probes and in the `web_browser` lane:
  `web_browser_back_pops_to_the_entry_below`,
  `web_browser_forward_pushes_the_entry_again_through_the_guard`,
  `web_a_vetoed_back_is_cancelled_before_it_commits`,
  `web_popstate_restores_the_entry_after_a_vetoed_back`, `web_a_reload_opens_older_entries_by_path`.
  Chrome, Firefox 147 and Safari 26.2 runs are rows of `crates/flui-native/platform-parity.toml`.
- §6, `crates/flui-widgets/tests/router.rs`: `push_for_result_of_another_type_is_refused_before_the_push`,
  `pop_with_a_value_of_another_type_keeps_the_page`, `a_pop_scope_hears_the_value_the_page_pops_with`,
  `maybe_pop_with_hands_the_value_back_when_refused`, `a_panicking_pop_scope_does_not_lose_the_result`,
  `a_pop_scope_of_another_result_type_is_reported_and_still_vetoes`; `tests/ui/pop_scope_new_infers_unit.rs`
  (pass) pins that `PopScope::new(…).on_pop_invoked(|_, pop| pop.outcome())` compiles unannotated.
- `tests/perf/navigation.rs`: `perf_a_guarded_push_allocates_what_an_unguarded_one_does` and
  `perf_a_nested_push_allocates_what_a_flat_push_does`, held by `Baselines`.

## Pros and cons of the options

### N1. Runs of one flat stack

- Good, because there is one owner, so restoration, the URL, Back order and history need no sync.
- Good, because it keeps ADR-0330 §1's "one stack, one URL" literally, and `back_stack`'s prefixes
  already produce the nested stack a deep link opens.
- Good, because Compose Navigation 3 takes the same shape for adaptive layouts: a scene reads
  several entries of one back stack at once.
- Bad, because parallel branches need parked runs (§3) beside the stack.

### N2. Nested Routers that own their stacks

- Good, because it is Flutter's and go_router's shape, and each level is independent.
- Bad, because the URL is composed from several owners, so a deep link, a restore and a browser
  move each have to reach every level in order, and each level's copy can miss an edit.
- Bad, because Back order becomes registration order: Flutter's `BackButtonDispatcher` lets "the
  latest one that called `takePriority`" win (`router.dart:1020-1048`), a nested navigator needs a
  `NavigatorPopHandler` to hear Android Back at all (`navigator_pop_handler.dart:40`), and
  go_router keeps fixing the same class: `PopScope` not called on root routes in v13
  (flutter/flutter#140869), on branch routes before 16.0.0, Back ignored after a branch switch
  before 18.1.4, and no back button inside a `ShellRoute` (flutter/flutter#144687, open).
- Bad, because `UrlOwnerSlot::pop_back` already has this shape for local navigators, and its order
  is mount order, not tree order.

### N3. A prefix with a layout

- Good, because it is the smallest change and matches Dioxus 0.7.
- Bad, because a layout has no navigator, so pages inside a shell cannot transition while the
  shell stays, and the nested back stack has no place to live.

### N4. The back stack as application state

- Good, because the application sees and edits a plain list (Compose Navigation 3, SwiftUI
  `NavigationStack(path:)`).
- Bad, because `Router::of`, `PageHandle` and the URL owner of ADR-0330 already give FLUI that
  list as `RouterHandle::stack`, and making the application own it moves guards, history and
  restoration into every application.

### G1. One synchronous guard, before the commit

- Good, because every edit, at every level, meets one function the application can read top to
  bottom, before any page mounts.
- Good, because the frame path stays synchronous and the guard cannot see a half-applied stack.
- Bad, because a feature module's guard is called by the application's function, not registered
  by the module.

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

### W1. Keyed entries, `pushState` writes, Navigation API reads with a `popstate` fallback

- Good, because Back and Forward work as users expect, and a Back to a known entry is a pop.
- Good, because a veto is cancelled before it commits in every browser with the Navigation API
  (Baseline since 2026-01-13: Chrome and Edge 102, Firefox 147, Safari 26.2), and still honoured
  after the fact elsewhere.
- Bad, because two read paths are kept and tested until the API is widely available.

### W2. The Navigation API alone

- Good, because one path, with `navigation.entries()` and `traverseTo`.
- Bad, because a browser before Firefox 147 or Safari 26.2 would lose history and Back.

### W3. `pushState`/`popstate`, Back as a new location

- Good, because it is what Flutter's web Router does
  (`PlatformRouteInformationProvider.routerReportsNewRouteInformation`, `router.dart:1520-1545`).
- Bad, because browser Back then reaches the app as `didPushRoute`, not a pop
  (flutter/flutter#71122, closed as intended), so a `PopScope` cannot veto it, the pages below are
  rebuilt from the location, and a pending result never sees its page pop.

### W4. The sentinel kept

- Good, because it is built and tested.
- Bad, because Forward restores nothing and the browser's history list shows one entry for the
  whole application.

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
  `packages/flutter/lib/src/widgets/router.dart:358` (`Router`), `:1020-1048`
  (`BackButtonDispatcher.takePriority`), `:1520-1545` (multi-entry history, `replace` by reporting
  type); `pop_scope.dart:83` (`PopScope<T>`, `onPopInvokedWithResult`); `routes.dart:1980`,
  `:2045` (`PopEntry<Object?>`); `navigator.dart:2749` (`Navigator.maybePop<T>`);
  `navigator_pop_handler.dart:40` (`NavigatorPopHandler`).
- go_router 18.2.0 changelog (<https://pub.dev/packages/go_router/changelog>): the redirect limit
  (2.1.0), `PopScope` on root routes (14.6.1), `PopScope.onPopInvokedWithResult` in branch routes
  (16.0.0), `onEnter` (16.3.0), Back after a branch switch (18.1.4). Issues:
  <https://github.com/flutter/flutter/issues/140869>, <https://github.com/flutter/flutter/issues/144687>,
  <https://github.com/flutter/flutter/issues/178984>, <https://github.com/flutter/flutter/issues/71122>.
- Flutter's `PopScope` migration: <https://docs.flutter.dev/release/breaking-changes/popscope-with-result>.
- TanStack Router, authenticated routes and `beforeLoad`:
  <https://tanstack.com/router/latest/docs/framework/react/guide/authenticated-routes>.
- Compose Navigation 3: <https://developer.android.com/guide/navigation/navigation-3>.
- SwiftUI `NavigationStack(path:)`: <https://developer.apple.com/documentation/swiftui/navigationstack>.
- Dioxus 0.7 `#[nest]`: <https://dioxuslabs.com/learn/0.7/essentials/router/routes>; Leptos
  `ProtectedRoute` (leptos_router 0.8.17):
  <https://docs.rs/leptos_router/latest/leptos_router/components/fn.ProtectedRoute.html>.
- The Navigation API: <https://html.spec.whatwg.org/multipage/nav-history-apis.html#navigation-api>,
  <https://developer.mozilla.org/en-US/docs/Web/API/NavigateEvent>; support:
  <https://web-platform-dx.github.io/web-features-explorer/features/navigation>,
  <https://caniuse.com/wf-navigation>; cancellable same-document traversals:
  <https://bugzilla.mozilla.org/show_bug.cgi?id=1805259>.

The order of building, one pull request each, each with its tests and the gaps line it closes:

1. `#[nest]` and `Nested<C>` in the derive, `RoutePathRef`, the round trip and the compile-time
   rejections; no runtime change.
2. Runs, `Outlet`, the erased `RouterHandle` core and Back through the flat stack; the nested
   navigators of `UrlOwnerSlot::pop_back` kept for local Routers.
3. Guards: `Router::guard`, `recheck`, the new `RouterError` and `NavigationRefused` variants.
4. Typed results: `returns`, `ResultType`, the refusals before the edit, `maybe_pop_with`,
   `PopScope<T>`, and the deletion of `RouteResultError`.
5. Entry keys and the report: `EntryKey`, `UrlOwner::generation` and `entries`,
   `SystemNavigationState::entries` and `vetoes_back`, `NavigationOp::Traverse`, and the coalescer.
6. The web host: `StackHistory` in place of `SingleEntryHistory`, the Navigation API and
   `popstate` read paths, and the `wasm-bindgen-test` suite.
7. Branches: `#[nest(…, branches)]`, parked runs, `Branches` and their restoration.

Revisit the `popstate` path when web-features marks the Navigation API widely available, and the
choice of R1 over R3 if a refused `push_for_result` reaches an application's users rather than its
tests.
