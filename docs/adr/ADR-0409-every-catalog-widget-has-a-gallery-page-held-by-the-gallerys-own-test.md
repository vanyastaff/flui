# ADR-0409: Every catalog widget has a gallery page, held by the gallery's own test

- **Status:** Accepted (2026-12-02)
- **Date:** 2026-12-02
- **Revised:** 2026-12-23 (§2: a `Text` is one element and builds no `RichText`; the rule stands)
- **Related:** [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md)
  §2 (the ladder a rule climbs; this one takes the compiler, a lint level and a test of the
  owning crate),
  [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md)
  (no program of its own holds a rule about the sources before the first release, and a rule
  no rung states is read for),
  [ADR-0330](ADR-0330-navigation-is-a-typed-router-reached-from-the-context.md) (the typed `Router` the gallery
  navigates with),
  [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  (the scenario `Tester` its pages are opened by),
  [ADR-0097](ADR-0097-no-process-global-state-gate.md) (no process-global registry)
- **Sources:** `storybookjs/storybook@74aae49` (stories are files a glob finds);
  Widgetbook's `@UseCase` annotations, <https://docs.widgetbook.io/guides/annotations>;
  `airbnb/Showkase@b722d73`; Zed's `component` crate, zed-industries/zed#24456 and #30705;
  `flutter/gallery@d12640d` `README.md` and `flutter/flutter` `dev/integration_tests/new_gallery`;
  `dtolnay/inventory` `README.md`, "WebAssembly and constructors"

## Context and problem statement

The three catalogs (`flui::widgets`, `flui::material`, `flui::cupertino`) exported 686 public
names at `496b0ab`, 267 of them views an application author places in a tree and one a namespace that holds
a view. Many have no caller outside
their own crate's tests, and a contributor who searches for the callers of such a widget finds
none and removes it as unused. The repository had a `widgets_gallery` and a dozen other demo
applications; they were deleted because most were checked by nothing and had gone stale
against the API.

| Fact at `496b0ab` | Value | Evidence |
|---|---|---|
| Names the three catalog roots export | 533, 128 and 25 | the `pub use` lists of each `src/lib.rs`, as `every_catalog_export_is_shown_or_classified` reads them |
| Views among them | 205, 52 and 10, and the `particles` namespace, which holds one more | a file of one `fn v<T: View>() {}` and a line `v::<flui::widgets::Name>();` for each name, compiled once: the lines that compile are views; a generic name is read by hand |
| Demo applications deleted for going stale | 13 demo examples and the interaction gallery, `widgets_gallery` among them | the "Removed" entry of the changelog that names `widgets_gallery` |

How does every widget get a caller a reader can find and a person can look at, in a form that
cannot go stale the way the deleted demos did?

## Decision drivers

- A widget's use has to be code the compiler checks: a renamed constructor or a removed widget
  must break a build, not a document.
- A new widget without a page has to fail a check a pull request runs. The pull-request gate is
  `clippy` and `test` on Linux (ADR-0375).
- No process-global registry (ADR-0097), and nothing the catalogs link for the gallery's sake:
  the catalogs sit below it and an application pays for no part of it.
- Rust has no reflection, and stable rustdoc has no machine-readable output: a test cannot
  ask the compiler, at run time, which exported names are views.
- Before the first release a rule takes a type or a test of the crate that owns it, not a
  program of its own with an allowlist that every pull request edits (ADR-0303 §2, ADR-0371).
- Two pull requests that add pages to different families edit no line in common, so the
  families can be written in parallel.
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
5. Pages that import the names they show through a macro, and a test of the gallery that
   accounts for every name a catalog root exports.
6. Option 5 with the lists of pages generated: a build script of the gallery that lists the
   files under `src/pages/` and writes the `mod` lines and the page lists (Storybook's glob).

## Decision

Chosen option: 5, because it is the only one in which the compiler holds one direction and a
pull-request test the other, with no registry at run time, nothing added to the catalogs and
no generated code.

### §1. The gallery is an application package on the facade

`examples/gallery` is the package `flui-gallery` (`tier-kind = "tool"`, unpublished): a library
with the pages and the shell, a binary that runs it in a window, and a `tests/` that drives it.
It depends on `flui` and on nothing else of the workspace, so it is an application as an
author would write one. Its manifest turns on the facade features its pages need: `material`
and `cupertino` for the two catalogs, and the feature that gates a view (`images` for
`Image::asset`) in the change that adds the view's page.

The test of §3 reads a catalog root without evaluating `cfg`: a name exported under a feature
is a name of the root, and its page turns the feature on. A root item is exported on every
target: the reader refuses a `cfg` that names anything but one feature, since a name a target
gates could be neither shown nor left out on the host the test runs on.

### §2. A page is a constant, and its names are imports

```rust
pub struct Page {
    pub slug: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub shows: Shows,
    pub stories: &'static [Story],
}

pub struct Story {
    pub name: &'static str,
    pub build: fn() -> BoxedView,
}
```

A page is a `const PAGE: Page` in a file of its own under `src/pages/<catalog>/<family>/`. A
family's `mod.rs` holds its `const FAMILY: Family`, the heading and the list of its pages, and
the catalog's `mod.rs` lists its families by name, one line each. The registry is `SECTIONS`,
immutable data; there is no registration at run time.

Each catalog's module defines `shows!`. A page file calls it once at module scope with the
names it shows:

```rust
shows!(Padding);
// expands to
use flui::widgets::{Padding};
const SHOWS: Shows = Shows::imported(&["Padding"]);
```

The import is the page's own import of the name, and the crate denies `unused_imports`. So a
name the catalog root does not export does not compile, and neither does a page whose code
never uses a name it shows. `Page::shows` is a `Shows`, which `shows!` alone builds, so a page
cannot name what it shows without importing it. The catalog a page belongs to is said once, by
the module its file is under.

A view the guide tells an application not to build itself (`RichText`, for which it writes `Text`)
has its page like any other: the page is the one application that builds it, and its summary
names the view an application writes in its place.

A story builds one state or variant of the widget from its public constructors. A widget that
is removed or whose constructor changes stops the gallery from compiling, which is what makes
the gallery a caller. That a story mounts the name, and does not only mention it in the file,
is read by the pull request's readers.

### §3. Every exported name is shown or classified

`examples/gallery/coverage.toml` holds for each catalog:

- `support`: one sorted list of the names that are not views (a state, a controller, an
  error, a callback type, a value a view is configured with), which have no page of their own.
- `pending`: the views, and a namespace that holds one, with no page yet, in one sorted list
  for each module the catalog root exports them from, with a blank line between the lists so
  that changes to two of them merge. A page takes its name out and a list that empties is
  deleted. Nothing is added, since a new widget comes with its page; a test of one tree cannot
  see what a change added, so a reader holds that.

The gallery's test `every_catalog_export_is_shown_or_classified` reads the `pub use` and
`pub mod` items of each catalog root and requires each public name to be in exactly one place:
the `shows` of one page, `pending` or `support`. A name in none, in two (two pages included),
or listed but no longer exported fails with the line to change;
`a_name_is_accounted_for_exactly_once` pins each of those cases. The reader of a root refuses
a form it does not read (a glob, an item defined in the root, a macro an attribute exports,
a comment after an item, an item that shares its line with an attribute or another item,
a `cfg` other than one feature) instead of passing over it, and
`the_root_reader_reads_named_items_and_refuses_the_rest` pins both. A root's `prelude` is not
read: a catalog's names are those of its root.

The test also refuses a `support` name the catalog's sources declare as a view, by an
`impl … View for Name` or a derive of a view trait
(`the_view_reader_finds_impls_and_derives`). The text does not find every view, so this
refuses and never clears.

The rule belongs to the gallery, so the test is the gallery's (ADR-0303 §2 rung 4); the
catalogs do not know the gallery exists. Whether a name put under `support` is in fact not a
view no rung states: it is a rule a reader holds (AGENTS.md, "Rules a reader holds"), as
ADR-0371 has it before the first release.

### §4. Every page is opened on every pull request

`every_page_opens_at_its_route_and_settles` mounts the gallery at each page's route on the
scenario `Tester` and requires, of every page, naming each page that fails:

- the title, the summary and every story's heading are found;
- no view of the page panicked in its build or its state. The tree keeps such a panic to the
  view and draws a `RenderErrorBox` in its place, which the end of a test does not raise, so
  the test counts those boxes when the page opens and after each change below;
- nothing animates when the page opens, each story a button starts animates once started,
  nothing animates after it is stopped again, and each story a button plays animates at the
  press and has stopped five seconds later;
- the end of the test, which requires the application settled, its frame clean and nothing
  left running after the unmount.

A view that animates for as long as it is mounted would never settle. Its story is built with
`motion::on_demand`: stopped when the page opens, under a button that starts and stops it. The
test presses the button of each such story in turn, requires the page to be animating half a
second later and stops it, so the running state is mounted, runs frames and is disposed under
test. A one-shot effect, a transition or an animated change would play once when the page
opens. Its story is built with `motion::on_press`: still when the page opens, under a `Play`
button whose presses it is built from. The test presses each `Play` in turn and requires the
page animating 100 ms later and no longer animating five seconds after the press; the button
has no ink of its own, so what animates is the story. A press that adds or removes a `Play` or
`Stop` button fails the check, since each story's button is found by its index among them.
`the_page_checks_refuse_each_broken_story` runs the same checks over stories made to break
each one.

A page is mounted under the gallery's shell in a window 800 wide and tall enough to hold every
story at once: a scroll view leaves what is far outside its viewport out of the semantics tree,
so a story below the window would be neither found nor started, and a page that outgrows the
window fails at the heading of the first story left out. A view that needs
its own application root, a window without the system's frame or a capability the test has
to script is shown by a story form the change that adds its page brings to this record; the
names of such views stay in `pending` until then.

### §5. One typed route per page

The shell is `MaterialApp::router` over `GalleryRoute { Home, Page { slug } }`: one router and
one theme for all three catalogs, since a page is opened by its route whichever catalog it is
of. The home is a lazy list of every page under its catalog and family; a page lists its
stories top to bottom. A slug is the page's stable address, unique in the gallery
(`every_page_has_a_unique_slug_and_something_to_show`).

### Consequences

- Good, because a widget has a caller outside its crate that `rg` finds and the compiler
  checks.
- Good, because a pull request that adds a catalog name fails until the name has a page or a
  classification, with a message that says which.
- Good, because a page is one new file, two lines in its family's `mod.rs` (`mod x;` and
  `&x::PAGE`) and one name out of its module's `pending` list. A new family adds its `mod`
  line and its line of the catalog's family list, both kept by name, so two changes that each
  add a family touch the same lines only when their names are neighbours.
- Bad, because a pull request that adds a non-view name to a catalog root edits
  `coverage.toml`: the cost ADR-0371 names for an allowlist, accepted here for one file whose
  failure message names the line.
- Bad, because `support` can hide a view from the check; a reader has to catch it.
- Bad, because the test reads source text and is held to the forms the roots are written in.
  A parser (`syn` over the same three files) would read every form for one more development
  dependency of the gallery; it is taken when a root needs a form the line reader refuses.
- Neutral, because a page shows that a widget builds, runs and settles under one environment
  (one platform convention, left to right, text scale 1), not that it is correct: the widget's
  own tests hold its behaviour.

### Confirmation

- The compiler: `shows!` imports every shown name from its catalog root into the page's file,
  and `#![deny(unused_imports)]` refuses a page that does not use one.
- `flui-gallery`'s tests, run by the `test` job on every pull request:
  `every_catalog_export_is_shown_or_classified` and `a_name_is_accounted_for_exactly_once`
  (§3), `the_lists_are_sorted_whole_and_named_once`,
  `the_root_reader_reads_named_items_and_refuses_the_rest` and
  `the_view_reader_finds_impls_and_derives` (§3),
  `every_page_opens_at_its_route_and_settles`, `the_page_checks_refuse_each_broken_story`,
  `an_on_demand_story_starts_and_stops` and
  `a_page_builds_what_its_stories_return` (§4),
  `every_page_has_a_unique_slug_and_something_to_show`, `a_route_with_no_page_says_so`,
  `the_home_opens_a_page_and_back_returns_to_it`, `the_home_names_each_catalog_and_family` and
  `the_home_builds_only_the_rows_it_shows` (§5).
- The readers of a pull request (AGENTS.md, "Rules a reader holds"): a name under `support`
  is not a view, `pending` gains no name, and a page's stories mount every name it shows.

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
- A variant asks the compiler: `support` written as a macro over the names, with a probe that
  fails to compile when a name is a view. The names under `support` are of mixed kinds (types, generic
  types, traits, functions, constants, modules), so each needs its kind and its type arguments
  beside it for the probe to name it, and the list becomes a second, hand-kept description of
  the catalogs. Not taken; "More information" says when it is revisited.
- The text search is taken one way, where being incomplete costs nothing: §3 refuses a
  `support` name the sources declare as a view.

### 5. Imported names and a test over every exported name (chosen)

- Good, because the check has no notion of "view" to get wrong: it accounts for every name.
- Good, because the compiler holds the direction a text reader is worst at (does the name
  exist, and does the page use it), and the test holds the one the compiler cannot (is
  anything missing).
- Bad, because of the `support` list and the text reader, as the consequences say.

### 6. Option 5 with generated lists of pages

- Good, because a page is one new file and no list of pages is edited by hand.
- Bad, because the modules of the gallery are then declared by generated code: `rustfmt` and
  an editor reach a page file only through the build script's output, and a file the script
  does not list is absent without a word, as in option 3.
- Bad, because the lists it removes are a family's own, which one change at a time edits; the
  lists two families share (`pending`, the catalog's family list) it does not touch.

## More information

Flutter's gallery shows what happens to a gallery that is a separate application: its
repository is marked deprecated, and the copy that stays alive is
`dev/integration_tests/new_gallery` in the framework's repository, which the framework's own
tests build. §4 takes that form from the start.

The gallery is not the `interaction_gallery` fixture the `flui-driver` spec asks for: that one
is a fixture of interactive widgets with stable identifiers for a driver to act on, and this
one shows every widget to a person and a compiler. Whether the driver's scenarios run against
this gallery is that spec's decision.

The spec `docs/plans/specs/widget-gallery/` holds the order in which the pending pages are
written. Revisit §3 when rustdoc's JSON is stable: a build step could then ask the compiler
which names are views, and `support` would go.
