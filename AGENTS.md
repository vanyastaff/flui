# AGENTS.md

FLUI is an open-source declarative UI framework for Rust: `View` → `Element` → `RenderObject` →
`Layer`, with `Semantics` alongside, rendered by `flui-engine` through `wgpu`. Pre-1.0: fix a bad
shape rather than work around it. This file holds what the code, a compiler error, a clippy message or
a CI log does not tell you.

## Rules by area

Read the row's file before you write or review anything of its area; `.claude/rules/` reminds a Claude Code
session when it reads a file of the first six.

| Area | Read |
|------|------|
| Rust under `crates/`, `src/` | [docs/agents/rust.md](docs/agents/rust.md) |
| Tests, benches, the testing kits | [docs/agents/tests.md](docs/agents/tests.md) |
| Views, widgets, packages, the gallery, examples | [docs/agents/views.md](docs/agents/views.md) |
| Render objects, layers, painting, the engine, shaders | [docs/agents/render.md](docs/agents/render.md) |
| Hosts, the platform contract, the runtime, `flui-app` | [docs/agents/hosts.md](docs/agents/hosts.md) |
| CI, tools, manifests, `.claude/`, this file | [docs/agents/tooling.md](docs/agents/tooling.md) |
| A review of a change or a design, an audit | [docs/agents/review.md](docs/agents/review.md) |
| The cause of a defect or of a slow place; which command answers a question about the running code | [docs/agents/instruments.md](docs/agents/instruments.md) |
| An ADR | [docs/adr/README.md](docs/adr/README.md) |
| A new widget, render object, capability, crate, package or example | [docs/extending.md](docs/extending.md) |
| One crate: its place, its invariants | [docs/crates.md](docs/crates.md); its `ARCHITECTURE.md`, in `docs/` for `flui-animation`, `flui-assets`, `flui-interaction` (`flui-log` and `flui-protocol` have a `README.md`) |
| How the layers and one frame work | [docs/architecture.md](docs/architecture.md) |

Wherever this repository says "Current forms" or "Rules a reader holds", it means these lists in the
area files:

- **Current forms:** where a concept has more than one form on `main`, new code uses the "Use" column.
  A form in the "Not" column is on its way out, and copying it is a defect even where the neighbouring
  code does it. The change that removes its last user deletes the form and edits the row.
- **Rules a reader holds:** no program checks these before the first release (ADR-0371, ADR-0375), so
  the author follows them and a review looks for a change that breaks one.

## Design stance

- **Not a Flutter port.** Declarative widgets, the View/Element/RenderObject split and
  constraints-down layout stay; the rest is idiomatic Rust, and a difference from Flutter is usually
  deliberate (ADR-0027). Other frameworks are a checklist of edge cases and of the defects their
  trackers record, read with `gh` or a shallow clone into the gitignored `.flutter/` or `.gpui/`. A
  behaviour crosses over, pinned by a test; a shape or a workaround does not.
- **The strongest design, not the most familiar.** A design or an ADR weighs at least one option beyond
  the conventional one, taken from current work and cited, and chooses on speed, memory, scale and the
  debt it leaves. Ownership and types replace the run-time checks another framework carries.
- **The agent sets the bar.** The owner describes the task; the agent writes its targets before the
  design: the numbers to meet and the API an application author will write, from FLUI's budgets and the
  best result reported elsewhere. They open the spec's `requirements.md`, or the pull request body as a
  `## Targets` table of target, bar and the test that holds it, which asserts all its row claims.
- **Rules are types:** the compiler first, a clippy lint next, then a tool CI already runs or a test of
  the owning crate (ADR-0303). A mistake made twice gets its rung or, where none fits, its row in an
  area file: patching the instance leaves the next change to repeat it.
- **The frame path is synchronous:** no `async` in build, layout or paint, no lock on per-node state
  touched in `perform_layout` or `paint`, none in a public signature.
- **Layers, not micro-crates:** a feature inside a layer is a module, and shared code moves down.

## Code for the next reader

The reader opens one file without the conversation that produced it.

- **A module is one concept behind a small surface**, its invariant held by a type, so that the wrong
  call does not compile. A new concept gets a module beside the file it grew out of; a source file has
  at most 3000 production lines.
- **A name says what the thing is or does**, in the term its field uses, and does not repeat its module
  path. `util`, `helpers`, `common`, `kit`, `Data`, `Info` and `Wrapper` name a bag, not a thing.
- **A comment says what the code cannot:** the invariant, the reason, the unit, the ADR. The change
  that produced the code belongs to the commit message, and so do process markers (`Cycle N`,
  `Phase B`, a slice label, "PR #N review").
- **Prose states the fact and stops**, in documents, comments, changelog lines and pull request bodies
  alike. `tools/prose-check.sh` refuses the long dash (U+2014) and listed filler words.

## Working here

Many agents work in parallel and across sessions, so state lives in the repository:

- **A feature runs on its owner-approved spec** in `docs/plans/specs/<feature>/` (`requirements.md`,
  `design.md`, `tasks.md`) and resumes from `tasks.md`: its status, the checked tasks, their evidence.
  A trap a read found goes into its task as "trap → the test or the commented line that will hold it",
  and the task is checked when that line resolves at `HEAD`. Requirement and task IDs live only there.
  The spec is deleted once its code and headless tests are on `main`; runs still owed on devices become
  rows of `crates/flui-native/platform-parity.toml`.
- **A decision that outlives the task** goes into an ADR or the crate's `ARCHITECTURE.md`. Plans,
  roadmaps, research, reviews and session notes stay out of the repository.
- **Build what is accepted before designing further:**
  [gaps](docs/gaps.md#accepted-adr-sections-not-built-yet) lists the accepted sections not built yet. A
  render pipeline change says which of the four kinds it is ([render](docs/agents/render.md)).
- **A pull request does what was asked.** A defect met on the way becomes an issue or an entry of
  `docs/gaps.md`, not more diff.
- **A feature adds no workflow, job or step that a pull request runs** ([closed list](docs/agents/tooling.md)).
- **A small fix waits for its batch.** A pull request takes runners and a reader's time whatever its size,
  so a fix under about 50 changed lines opens none of its own. It goes into the open pull request it
  belongs to, or becomes a GitHub issue with the label `batch` and its `area:` label: the file and
  line, what is wrong, the fix if known. The next pull request of that area takes the open ones with it
  and names each in its body as `Closes #N`; with no larger change under way, a batch goes out once
  five of them wait or the oldest is a day old. Alone goes only what others wait for: a red `main`, a
  security fix, a defect that stops another pull request.
- **A replacement finishes in its own change.** It moves every user of the old form, documents
  included, and deletes the form, or marks it `#[deprecated(note = "use …")]` with a `docs/gaps.md`
  entry for what is left.
- **A document states the current rule,** rewritten when the rule changes: no "Amended" line over an
  unchanged body, no dated entries. An ADR follows [its own rule](docs/adr/README.md).
- **One source per fact.** A count, a status, a version or a list lives in one place (a manifest,
  `platform-support.toml`, `docs/gaps.md`) and other documents link it. A change to a fact that was
  copied anyway corrects each copy.
- **A consumer-visible change** adds a fragment under [`changelog.d/`](changelog.d/README.md); no pull
  request edits `CHANGELOG.md`.
- **One writer per file set.** A task is its own worktree, branch and pull request. Worktrees share one
  stash stack, so work is set aside in a WIP commit, and nobody resets a checkout someone else may use.
- **A sweep starts with one:** a workspace-wide change is carried through one crate, with its features,
  examples, shaders and tooling green, before it is repeated.
- Commits are `area: what changed`. No Python, Perl or PowerShell scripts for edits. A red `main` or full
  lane is fixed forward within the hour or reverted.
- **This guide is the process.** A plugin, skill or hook that brings another one (roles, review steps,
  where a spec lives, which checks run) yields to it.

## Commands

### Checking a change

Cargo runs through heli, which queues builds on a shared machine: `cargo heli <arguments>`. Where it is
not installed, as in a cloud session, plain `cargo <arguments>`. A delegated worker checks the crates it
touched, in the foreground, and whoever coordinates runs the workspace-wide checks once.

- **Before a pull request:** `cargo fmt --all`, `clippy --all-targets -- -D warnings` and `nextest run`
  on the changed crates, and on their dependents when a public API changed. Once is enough: after a
  failure rerun what failed, and rerun nothing while no file changed.
- **Ask the running code before reasoning about it.** `flui check` reports what is broken, slow or
  leaking in an application, `--against` what a change made worse, `flui inspect` shows where a frame's
  time went, `flui test --review` what moved on the screen
  ([which command answers what](docs/agents/instruments.md)). A change that claims speed or memory
  gives the numbers from before and after.
- **Documents only:** the steps of the `checks` job in `ci.yml` (typos, taplo, lychee,
  `tools/prose-check.sh`, the shell steps). `docs/gaps.md`, `docs/platform-parity.md` and
  `docs/version-map.md` are read by tests: `nextest run -p flui-native -p flui-cli -p flui-macros`
  too. A relative link stays inside the repository; lychee does not notice one that leaves it
  (ADR-0383 §4).
- **A pull request runs Linux alone** (ADR-0370); the rest runs over main every four hours (ADR-0493) or
  nightly. So a change to a native backend, a shader, a feature or a trybuild case is checked locally
  first, or on its branch with `gh workflow run CI --ref <branch>`
  ([command per job](docs/testing.md#ci-jobs-and-their-local-commands)). One that moves a perf count is
  run with `gh workflow run Perf --ref <branch>`.
- nextest skips doctests: `cargo test --doc`. Each worktree keeps its own `target/`; a shared
  `CARGO_TARGET_DIR` links another worktree's sources.

## Definition of Done

New behaviour has a test that fails without it, written through the public API from `tests/`
([where each kind lives](docs/agents/tests.md)). Every concrete `RenderBox` and `RenderSliver` has a
`render_object_harness` row. A platform-support change updates `platform-parity.toml` and
`docs/gaps.md`.

## Before each push: the recurring defects

Each of these has shipped more than once. Read your own diff against the ones it touches and know the
line that answers them; a reviewer asks the same. Items 10, 13 and 14 are answered by
`tools/preflight.sh` (`--since <the head the review read>` for a fix), whose report goes under
`## Preflight` with an answer under each line ([how](docs/testing.md#a-changes-own-lines)).

1. **User code run under a guard.** A callback, a waker's `wake`, `clone` or `drop`, the `Drop` of a
   replaced or captured value, `Into`, `Display` and a `tracing` event are user code: release borrows and
   locks and commit the state before each.
2. **A panic in user code** that leaves a flag set, a slot held or captures lost, or replaces the first
   failure with the second. Take each point alone, two at once, and the next operation after the catch.
   `thread::panicking()` is false after a catch. A destructor that panics during an unwind aborts, as in
   std: no guard for it (ADR-0281).
3. **Accepted work dropped.** Every request, waker, obligation and hold is delivered, or refused with a
   typed error, on success, panic, cancel, owner retirement and a full queue. The reverse too: a wake or
   a deadline nothing serves spins the loop.
4. **An answer matched to "the current one"** instead of by ticket or generation. It may come late,
   after a write, or after focus or the owner moved.
5. **Identity by label.** A cache or coalescing key holds everything the result depends on, by typed ID;
   a mark or a failure names the right frame, window and owner.
6. **Untrusted input** is checked by an allow-list, sized before it is decoded or copied, and what it
   names is checked on the opened handle, not by name before the open. Every queue, cache and walk is
   bounded.
7. **A rule held by one host or caller** instead of at the seam, headless included; a fast route whose
   answer differs from the general one's.
8. **A copy of state that misses its source.** For each mirror, cache or snapshot, list the source's
   fields and every operation that changes them: reorder, removal, hiding, a failed read.
9. **Arithmetic:** intermediate overflow, lost precision, non-finite geometry published, units, clocks,
   0- versus 1-based indexes.
10. **A test that passes without the fix** or never reaches the path it names; the test a review fix
    adds is the usual case. The preflight's mutation run shows the lines no test pins: each surviving or
    unreached mutant gets a test, or the reason it changes nothing. It also tries each `Red-check:` diff
    the change wrote. A regression's fix is taken out by hand to see its test fail, or named that way.
11. **A record that says what the code does not,** the most frequent one: an ADR, a comment, a changelog
    line or a pull request body written for one round and left when the next changed the code, or a
    count or citation copied unchecked. Reread every sentence the diff adds or keeps beside changed code.
12. **A fix of one instance.** Apply it to every similar point of the change, not only the line the
    reviewer named.
13. **A replaced form still alive.** Name what the diff replaces, search its name and its old wording in
    code and documents, and bring them to zero or to a deprecation with its gap entry.
14. **An expectation moved to turn a check green:** a `*.stderr`, a `*.snap`, a protocol schema, a
    baseline, a removed or ignored test, a `deny.toml` or `typos.toml` value. Say why the old one was
    wrong, or fix the code.
15. **State spread over several flags or records** whose rules disagree for some order of events. The
    cure is one owner, not one more rule.
16. **A check that covers only the forms its author wrote,** so an unusual form passes or a valid one is
    refused.
17. **A target the author did not build:** a feature, an example, a shader, another operating system.

## Before a merge

The author merges once CI is green, no finding is open and `tools/merge-check.sh` passes: main has
usually moved since the CI run, and code for the web and the other hosts is built by no pull request
([what it asks](docs/testing.md#before-the-merge)). Whether someone reads the change first is
the author's call, made on what a defect would cost:

| The change | The read |
|------------|----------|
| Documents, tests, CI, a mechanical change, a contained fix with its regression test | none: `No independent read: <reason>` |
| Behaviour inside an accepted design | one fresh reader over every lens, or CodeRabbit (`@coderabbitai review`) where its limit allows |
| Public API, unsafe code, concurrency, unwinding, untrusted input, several crates at once | a reader per lens and a judge (the workflow `review-before-merge`) |
| A decision: an ADR or a spec's `design.md` | the same with the design lenses. **A design is read before its code:** a defect it allows costs the most rounds once it is code |

The preflight runs first, over the same committed head. The implementer does not review and the
reviewer does not implement. Each finding is answered under `## Review`: fixed, with its class
(item 12), or refuted by a line or a test. A fix that changes behaviour is read once more, by the lenses
that found something. A reader that cannot be started never holds a green pull request.
[docs/agents/review.md](docs/agents/review.md) says how a read is run and recorded.

## ADR Policy

ADRs record the cross-crate decisions the code follows; code that disagrees with an accepted one is a
defect in one of them. A change of decision is a new ADR that supersedes the old, and it reaches every
record that states the old rule in the same pull request ([shape and rules](docs/adr/README.md)).

## Review guidelines

For Codex, CodeRabbit, Claude Code Review and the readers above; [`REVIEW.md`](REVIEW.md) sets severity
and scope. Report a defect with its failure scenario (state, operation, wrong result, `file:line`), and
code an experienced Rust developer would be embarrassed by, with the better shape:

- a recurring defect above, a "Not" form, or a broken "Rules a reader holds" of the area's file;
- a stub in place of the behaviour, a new `pub` item that no production path reaches and no follow-up
  names;
- a pixel claim whose samples do not distinguish fixed from broken;
- a shape carried over from another framework: Dart-style names, setter and getter pairs.

Not a finding: a native or GPU path not yet run on its platform, where the body names the run it needs.

## Changing this file

A rule enters when the code does not show it, it has gone wrong more than once, and it is specific
enough to act on; a rule for one area goes into that area's file. A line leaves when the compiler, a
lint or a test holds it. The file stays under 24 KiB: every session pays for each line, and Codex reads
the first 32 KiB and nothing after.
