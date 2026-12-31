# ADR-0634: The bans of `clippy.toml` hold in tests too, and a sleep is one of them

- **Status:** Accepted (2026-12-31)
- **Date:** 2026-12-31
- **Supersedes:** [ADR-0303](ADR-0303-a-rule-takes-the-first-rung-that-states-it-and-an-xtask-gate-is-the-last.md) §5, its last paragraph only: test
  code was exempt from the entries of `clippy.toml` by one allowance a crate. Unchanged: an exception is an expectation
  at its site, never on a file or a module.
- **Related:** [ADR-0287](ADR-0287-owner-state-is-committed-before-user-code-runs.md) (the catchers that replace
  `catch_unwind`), [ADR-0408](ADR-0408-a-lock-is-parking-lots-which-does-not-poison.md) and
  [ADR-0416](ADR-0416-text-shapes-per-ui-runtime-over-parley-and-crosses-the-display-list-as-neutral-runs.md) §3 (the lock entries),
  [ADR-0371](ADR-0371-before-the-first-release-no-xtask-gate-holds-a-rule-about-the-sources.md) (no scan of the sources
  holds a rule)

## Context and problem statement

One lint, `clippy::disallowed_methods`, carries every entry of `clippy.toml`, so an allowance of it hides them all.
ADR-0303 §5 gave each crate two: on the root for its `#[cfg(test)]` modules, and on `tests/main.rs`. They were meant for
`catch_unwind`. They let in as much of everything else, and a rule about tests could only be words: the calls of
`thread::sleep` in tests doubled in six weeks while a guide asked for none.

A sleep guesses when something will have happened. On a loaded machine it is too short and the test fails at times; on
every other it is too long and each run pays for it. Production code has the same defect with a user waiting: some seventy
sites slept, and nothing said which of them had an event to wait for.

Which rule holds a wait to its event, in production code and in tests alike?

## Decision drivers

- The compiler's own tools hold a rule, and no scan of the sources does.
- An exception says at its site why it stands, and goes with the site.
- The workspace is not moved in one change: some 600 calls in tests stand behind the allowances.

## Considered options

1. The entries hold in tests, an exception is an expectation on its statement, and the allowances of ADR-0303 §5 go
   crate by crate.
2. A second configuration for tests, chosen by `CLIPPY_CONF_DIR`.
3. An expectation on each test module.
4. A scan of the sources for the name of the call.
5. A rule in the guide for tests.

## Decision

Option 1.

**§1. A wait is for its event.** `std::thread::sleep` is an entry of `disallowed-methods`. What a thread waits for tells
it: through a channel, a `CrossThreadCondvar` with a deadline, or `std::thread::park_timeout` with an `unpark` where a
thread that works at an interval is to end at once. A test waits for time inside FLUI on a virtual clock, and for what
is outside the application through `flui_foundation::testing::eventually`.

**§2. A site where nothing tells of the event** keeps its sleep, with
`#[expect(clippy::disallowed_methods, reason = "ADR-0634: …")]` on that statement. The reason names what is waited for
and why it tells nobody. Three kinds are right:

- the standard library or the system has no such wait: a child process, a thread's end or a file lock within a limit,
  a window that another process owns;
- the time is itself what is waited for: the pace of a frame, a pause the caller asked for, a script that plays a slow
  peer;
- nothing happening is what is waited for, and no later event shows that it did not.

That a wait is short, or that a loop bounds it, is no reason.

**§3. Test code holds every entry.** What replaces each in a test: `flui_foundation::panic::catch` for `catch_unwind`,
`CrossThreadMutex` for a lock of std, §1 for a sleep. A crate whose tests are not moved yet keeps its allowance, with a
reason that cites this section, and [the list of them](../gaps.md#tests-of-most-crates-are-not-held-to-the-bans-of-clippytoml)
only gets shorter: a crate that has none gets none, and its exceptions are those of §2.

**§4. A second `clippy.toml` is the root's but for what a test names.** clippy reads the nearest file alone, so the one
of `flui-painting`, whose text path bans FLUI's own lock too (ADR-0416 §3), repeats the root. A test of that crate
compares the two and names the entries that differ.

### Consequences

- Good, because a sleep is refused where it is written, by the check that refuses the other bans.
- Good, because the reasons are read together with `grep "ADR-0634"`, and an expectation whose site found its event is
  an error until it is removed.
- Good, because the end of a hot reload, of a spinner and of a check of the X11 guard waits out no interval.
- Neutral, because a site that polls keeps polling: the reason records why, and does not make the wait better.
- Bad, because the allowances stand until each crate is moved, and until then a new sleep in its tests is not refused.
- Bad, because a pull request runs clippy for Linux alone: a site under another system's `cfg` is refused by the run
  over main.

### Confirmation

- `cargo clippy --workspace --all-targets -- -D warnings`, and the same lints for the other systems in the run over main.
- `this_crates_configuration_is_the_roots_but_for_the_text_path` in `crates/flui-painting/tests/clippy_configuration.rs`
  (§4).
- `a_watcher_ends_within_its_interval` in `crates/flui-hot-reload/src/hook/tests.rs` (§1).
- The gap entry names the crates of §3 and goes with the last of them.

## Pros and cons of the options

### 1. The entries hold in tests, crate by crate

- Good, because one file and one run of clippy hold one rule for all code.
- Bad, because each hand-written `catch_unwind` in a test has to be moved as well, which is most of the work.

### 2. A second configuration for tests

- Good, because the tests need not be moved off `catch_unwind`.
- Bad, because clippy has one configuration a run: a second run of the workspace in each pull request, and a second copy
  of the file to keep alike.

### 3. An expectation on each test module

- Good, because it is quick to write.
- Bad, because it hides the other entries in that module, which is what the allowance of a crate does.

### 4. A scan of the sources

- Good, because it can tell a test from production code.
- Bad, because it reads text and not calls (an import by another name passes), and ADR-0371 removed such gates.

### 5. A rule in the guide

- Good, because it costs nothing.
- Bad, because it was there while the number doubled.

## More information

`tokio::time::sleep` and `flui_scheduler`'s timers are not entries: they hold no thread, and the runtime's virtual clock
drives them in a test.
