# ADR-0409: Every catalog widget has a gallery page, held by the gallery's own test

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Related:** [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  §2 (the ladder a rule climbs; this one takes rungs 1 and 4),
  [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  (no program of its own holds a rule about the sources before the first release),
  [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (the typed `Router` the gallery
  navigates with),
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the scenario `Tester` its pages are opened by),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no process-global registry)
- **Sources:** `storybookjs/storybook` (stories are files a glob finds); Widgetbook's
  `@UseCase` annotations, <https://docs.widgetbook.io/guides/annotations>;
  `airbnb/Showkase`, <https://github.com/airbnb/Showkase>; Zed's `component` crate,
  zed-industries/zed#24456 and #30705; `flutter/gallery`, <https://github.com/flutter/gallery>,
  and `flutter/flutter` `dev/integration_tests/new_gallery`; this repository's pull request
  1827, which deleted its demo applications

## Context and problem statement

The three catalogs (`flui::widgets`, `flui::material`, `flui::cupertino`) export 686 public
names, 267 of them views an application author places in a tree and one a namespace that holds
a view. Many have no caller outside
their own crate's tests, and a contributor who searches for the callers of such a widget finds
none and removes it as unused. The repository had a `widgets_gallery` and a dozen other demo
applications; pull request 1827 deleted them because most were "unchecked by anything" and had
gone stale against the API.

| Fact | Value | Evidence |
|---|---|---|
| Names the three catalog roots export | 533, 128 and 25 | the `pub use` lists of each `src/lib.rs` |
| Views among them | 205, 52 and 10, and the `particles` namespace, which holds one more | a probe that asks the compiler `T: View` for each name |
| Demo applications deleted for going stale | about 70 examples and probes | pull request 1827 |

How does every widget get a caller a reader can find and a person can look at, in a form that
cannot go stale the way the deleted demos did?

## Decision drivers

- A widget's use has to be code the compiler checks: a renamed constructor or a removed widget
  must break a build, not a document.
- A new widget without a page has to fail a check a pull request runs. The pull-request gate is
  `clippy` and `test` on Linux (ADR-0375).
- No process-global registry (ADR-0097), and nothing the catalogs link for the gallery's sake:
  the catalogs sit below it and an application pays for no part of it.
- Rust has no reflection, and stable rustdoc has no machine-readable output: the set of views
  cannot be asked of the compiler from outside it.
- Before the first release a rule takes a type or a test of the crate that owns it, not a
  program of its own with an allowlist that every pull request edits (ADR-0303 §2, ADR-0371).
- Two pull requests that each add a page must not edit the same lines.
- What the deleted demos lacked: every page is opened by a test on every pull request.

## Considered options

1. A written rule: a widget comes with a gallery page, and the readers of a pull request hold
   it.
2. Link-time registration: each widget registers itself with a derive and the gallery collects
   the registrations (Zed's `component` crate, over `linkme` and then `inventory`).
3. Generated registration: an annotation on each use case and a generator that writes the
   directory (Widgetbook's `@UseCase` with `build_runner`, Showkase's annotation processor); in
   Rust a build script over rustdoc's JSON.
4. A manifest of widgets the gallery keeps by hand, held to the catalogs' sources by a test
   that reads which types implement a view trait.
5. Pages that name what they show through a macro that imports each name, and a test of the
   gallery that accounts for every name a catalog root exports.

## Decision

Chosen option: 5, because it is the only one in which the compiler holds one direction and a
pull-request test the other, with no registry at run time and nothing added to the catalogs.

### §1. The gallery is an application package on the facade

`examples/gallery` is the package `flui-gallery` (`tier-kind = "tool"`, unpublished): a library
with the pages and the shell, a binary that runs it in a window, and a `tests/` that drives it.
It depends on `flui` with `material` and `cupertino` and on nothing else of the workspace, so
it is an application as an author would write one.

### §2. A page is a constant, and its names are imports

```rust
pub struct Page {
    pub slug: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub shows: &'static [&'static str],
    pub stories: &'static [Story],
}

pub struct Story {
    pub name: &'static str,
    pub build: fn() -> BoxedView,
}
```

A page is a `const PAGE: Page` in a file of its own under `src/pages/<catalog>/<family>/`, and
its family's `mod.rs` lists it. Each catalog's module defines `shows!`, which expands to the
names as strings and to `use flui::<catalog>::{Name as _, …}`: a name the catalog root does
not export does not compile. The catalog a page belongs to is said once, by the module its
file is under. The registry is `SECTIONS`, immutable data; there is no registration at run
time.

A story builds one state or variant of the widget from its public constructors. A widget that
is removed or whose constructor changes stops the gallery from compiling, which is what makes
the gallery a caller.

### §3. Every exported name is shown or classified

`examples/gallery/coverage.toml` holds two sorted lists for each catalog:

- `pending`: views, and a namespace that holds one, with no page yet. A page takes its name
  out; nothing is added, since a new
  widget comes with its page; the list is deleted when it is empty.
- `support`: names that are not views (a state, a controller, an error, a callback type, a
  value a view is configured with), which have no page of their own.

The gallery's test `every_catalog_export_is_shown_or_classified` reads the `pub use` and
`pub mod` items of each catalog root and requires each public name to be in exactly one place:
the `shows` of a page, `pending` or `support`. A name in none, in two, or listed but no longer
exported fails with the line to change. The reader of a root refuses a form it does not read
(a glob, an item defined in the root, an exported macro) instead of passing over it, and
`the_root_reader_reads_named_items_and_refuses_the_rest` pins both.

The rule belongs to the gallery, so the test is the gallery's (ADR-0303 §2 rung 4); the
catalogs do not know the gallery exists. Whether a name put under `support` is in fact not a
view is read by the pull request's readers: the test cannot ask the compiler.

### §4. Every page is opened on every pull request

`every_page_opens_at_its_route_and_settles` mounts the gallery at each page's route on the
scenario `Tester`, finds the title, the summary and every story's heading, and ends the test,
whose end checks require the application settled and its frame clean. A story that panics,
never settles or leaves a ticker running fails the pull request that adds it or the one that
changes its widget.

### §5. One typed route per page

The shell is `MaterialApp::router` over `GalleryRoute { Home, Page { slug } }`. The home is a
lazy list of every page under its catalog and family; a page lists its stories top to bottom.
A slug is the page's stable address, unique in the gallery
(`every_page_has_a_unique_slug_and_something_to_show`).

### Consequences

- Good, because a widget has a caller outside its crate that `rg` finds and the compiler
  checks.
- Good, because a pull request that adds a catalog name fails until the name has a page or a
  classification, with a message that says which.
- Good, because a page is one new file and one line of its family's list.
- Bad, because a pull request that adds a non-view name to a catalog root edits
  `coverage.toml`: the cost ADR-0371 names for an allowlist, accepted here for one file whose
  failure message names the line.
- Bad, because `support` can hide a view from the check; a reader has to catch it.
- Bad, because the test reads source text and is held to the forms the roots are written in.
- Neutral, because a page shows that a widget builds and settles, not that it is correct: the
  widget's own tests hold its behaviour.

### Confirmation

- The compiler: `shows!` imports every shown name from its catalog root.
- `flui-gallery`'s tests, run by the `test` job on every pull request:
  `every_catalog_export_is_shown_or_classified`,
  `the_root_reader_reads_named_items_and_refuses_the_rest`,
  `every_page_has_a_unique_slug_and_something_to_show`,
  `every_page_opens_at_its_route_and_settles`, `the_home_opens_a_page_and_back_returns_to_it`,
  `a_page_builds_what_its_stories_return`, `the_home_names_each_catalog_and_family` and
  `the_home_builds_only_the_rows_it_shows`.

## Pros and cons of the options

### 1. A written rule

- Good, because it costs no code, and it is where ADR-0371 puts a rule about the sources.
- Bad, because the failure it answers is a contributor who did not read a rule: a widget
  removed as unused is removed by someone who searched and found nothing.

### 2. Link-time registration

- Good, because a widget and its preview sit in one file and no list is edited.
- Bad, because the registry is a process-global static (ADR-0097) that every binary linking
  the catalog carries, unless a feature gates it in each catalog.
- Bad, because both crates depend on linker behaviour: Zed moved from `linkme` to `inventory`
  (zed-industries/zed#30705), and `inventory` on wasm32 needs the constructors called by hand.
- Bad, because a widget that does not register is not detected: it has the gap of option 1.

### 3. Generated registration

- Good, because the directory cannot disagree with the annotations.
- Bad, because the only machine-readable list of a crate's items is rustdoc's JSON, which
  needs a nightly toolchain and has no stable format.
- Bad, because a widget nobody annotated is not detected, as in Storybook, where a component
  with no story file is absent without a word.

### 4. A manifest held by a test that reads view impls

- Good, because only views are listed.
- Bad, because the source text does not say which types are views: a search for
  `impl … View for` over the three crates finds 258 names where the compiler finds 267 views, missing the generic views, the
  type aliases (`SliverList`, `SliverGrid`) and the views defined in `flui-view`. A check that
  passes over nine widgets is the defect it was written against.

### 5. Imported names and a test over every exported name (chosen)

- Good, because the check has no notion of "view" to get wrong: it accounts for every name.
- Good, because the compiler holds the direction a text reader is worst at (does the name
  exist), and the test holds the one the compiler cannot (is anything missing).
- Bad, because of the `support` list and the text reader, as the consequences say.

## More information

Flutter's gallery shows what happens to a gallery that is a separate application: its
published build was taken down and its repository points to an archive, and the copy that
stays alive is `dev/integration_tests/new_gallery` in the framework's repository, which the
framework's own tests build. §4 takes that form from the start.

The spec `docs/plans/specs/widget-gallery/` holds the order in which the pending pages are
written. Revisit §3 when rustdoc's JSON is stable: a build step could then ask the compiler
which names are views, and `support` would go.
