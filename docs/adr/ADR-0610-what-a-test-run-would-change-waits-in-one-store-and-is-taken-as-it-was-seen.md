# ADR-0610: What a test run would change waits in one store, and a reader takes the bytes they were shown

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Supersedes:** [ADR-0238](ADR-0238-flui-driver-protocol.md) §10 only for the clause of the parity
  rows a scenario declares, and §12 only for the sentence on review, reports, devices and flake triage
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  §6 (goldens, and who may bless one);
  [ADR-0589](ADR-0589-a-layout-is-kept-as-the-boxes-of-its-elements-and-what-moved-is-said-in-changes-that-are-alike.md)
  §3 (a layout held to a file);
  [ADR-0598](ADR-0598-a-golden-drawn-on-another-adapter-is-held-to-look-alike-by-two-measures-an-edge-does-not-move.md)
  §3 (nothing drawn on another adapter is blessed)
- **Sources:** cited inline by address, read on 2026-12-30

## Context and problem statement

A golden or a layout that differs fails its test. To see the change an author opened three pictures by
hand, or read a panic. To take one of several they ran `flui test --bless <filter>`, which builds and
runs again and takes whatever that run draws, seen or not, with everything else the filter reaches.

How does an author see each change of a run with its numbers and files, and take one of them, so that
what is taken is what was seen?

## Decision drivers

- What becomes the reference is the bytes the reader was shown, and equals what a bless writes.
- Nothing is taken over a file that changed since the test read it.
- Goldens and layouts, and a kind that joins later, go one way.
- Nothing new for a test's author to write, no program to install, no server.
- A record names files to write, and a test program filled it: it is untrusted input.

## Considered options

1. The hold leaves the bytes in one store in cargo's directory, and a front end moves them.
2. Take by running the test again with a bless for one reference.
3. The candidate beside the reference, as `.new`.
4. `cargo insta` as the engine.
5. A local page with buttons.

## Decision

Chosen option: 1, because it alone writes what was seen, without a build, and finds what waits without a
walk of the sources.

### §1. A hold that differs leaves a candidate

`flui_foundation::testing::references` owns it beside the policy and the log of a run:
`ReferenceRun::differs(&Candidate)` for what differs, `ReferenceRun::settled(outcome, reference)` for
every other end of a hold, a difference of which no candidate is left among them. A kind of reference joins by these two calls. `Candidate` holds the exact bytes a
bless would write, what the hold read of the reference, and of each file the bytes are right beside (for a
golden its `goldens.toml`), a picture of the difference where the kind has one, and the numbers in words.

The store is the directory `FLUI_PENDING_REFERENCES` names, and there is none without it. `flui test`
names `<target>/flui-pending`. Other runners may set it by `[env]` of `.cargo/config.toml`. Nothing
searches for a store, so a test that makes a difference on purpose leaves none in a real one.

A slot is `<store>/<digest of the reference's path>/<digest of the holder>/`. The holder is the test, by the
name of its thread, its program without cargo's hash, and its package, by the `CARGO_MANIFEST_DIR` cargo gives a
running test: two packages may each have a test of one name and hold one file. A hold replaces its own slot. One that
matches, is blessed or is found unchanged withdraws its own and no other, since two tests may hold one file and
disagree. A frame that no bless would write (another adapter, no renderer, alike) leaves nothing and
withdraws nothing. Slots are made whole under another name and renamed in. A store takes 1024 and says so
at the next. The record of a slot goes before its files, so that one whose files another program holds open is no
change any more, and a failure says so where even the record stays. A summary is whole up to 64 KiB and says where it is cut; a file above 128 MiB is not kept.

The path in a record is the canonical one: links followed for as much of it as exists, then the rest, so
the first layout of a project has one too.

### §2. A take compares, then renames

A change is named by a digest over its reference's path, the reference's bytes when held, or that there were
none, and the candidate's bytes. `flui test --review` reads the store in `flui-cli`
(`commands/test/pending.rs`), and a take writes only when all of this holds:

- the slot still has that change, and the candidate the bytes the record states;
- the reference is what the hold read, and so is each file beside it; otherwise the change is out of date,
  and the test is to be run again;
- the reference is in the workspace, by its canonical path, looked up again before a directory is made for it.

The bytes go to a temporary file beside the reference and are synced, all of the above is compared again, and
the file is renamed over the reference, or, where there was none, only to where there still is none. Then the slot goes,
with every other of that reference that holds the same bytes. A failure at any point leaves the slot and
the reference as they were. To refuse a change is to delete its slot.

Slots whose reference is outside the workspace are counted and never written. Every file is sized before it
is read, every directory's walk is bounded, and a record with a relative path, a step back, a control
character or an unknown line is not read. What a test wrote is shown with its control characters
written out.

`flui-cli` keeps its own copy of the format's names, as it does for the log: the binary that ships does not
turn on the `testing` feature of `flui-foundation`. A test holds the reader to the writer.

### §3. A person takes, at a terminal

`flui test --review` shows each change with its numbers and the paths of before, after and difference, and
asks. Where the CLI may not prompt (`CI`, no terminal, `--non-interactive`, `--json`) it lists the
same, takes nothing, says which of these it was, and exits 1 while anything waits. There is no switch that
takes all: that is `--bless`.

### §4. No run deletes a change by inference

A change goes when its own holder no longer differs, when a reader takes or refuses it, or with
`cargo clean`. That a run did not come to a hold says nothing of the change it left: the test may be ignored,
filtered out, of another package that holds the same file, of another target or run at the same time, or it
failed before the hold or found no renderer. Only a person knows that a test is gone, so the review names
each holder and says how long ago it left the change, and the person refuses it.

Three things go at the end of a `flui test` and at the start of a review, since no reader can want them:

- a slot whose change was taken away while its files stayed. It has no record, or an empty one, and is neither
  counted nor told meanwhile;
- a day after it was left, a change of a file outside the workspace whose directory is gone, as a test over a
  temporary directory leaves. For a file whose directory was not there yet, the directory meant is the nearest
  that there was, which the record names. The day is for a workspace that is unmounted or switched away, whose
  changes are wanted when it is back;
- a slot that a hold began a day ago and never finished.

What cargo's directory holds is outside the workspace, though it is in it: tests make their scratch files there.

A store that is full makes room for one more by the changes whose directory is gone, however new they are and
of whatever workspace. The day does not hold there: one run of tests over temporary directories may fill
the store, and what would then be refused is a change of a file that is there. What is lost if the directory
comes back is drawn again by its test.

A slot that cannot be read is told, to a program as `test.unreadable`, and fails the review, whether anyone is
asked or not.

Rejected: a run of everything drops what it did not touch. It asks each run to prove that it held all there
is, which the list above shows it cannot, and what it gets wrong is a change nobody has seen.

### §5. What the driver's self-contained set no longer asks for

- **SARIF.** GitHub shows a result only at a location in the repository, which a finding on a package's view
  has not, and closes an alert the next upload lacks, though an exploration that did not reach a screen
  mended nothing
  (https://docs.github.com/en/code-security/reference/code-scanning/sarif-files/sarif-support).
- **A method that writes reports.** Each command writes its own: `flui test --junit`,
  `flui check --save`.
- **`--repeat`.** `flui test --retries` names a test that passes when run again and never hides it, an
  exploration says how often a failure came back, and nextest has stress runs.
- **`device.*`.** No matrix names a device, and to create one downloads a system image unasked.
  `flui emulators` lists and starts what there is.
- **Parity rows declared by scenarios, and a gate over them.** The matrix is rendered from
  `platform-parity.toml`, whose tests hold each cell of a nightly section to a test of the sources by
  name.

### Consequences

- Good, because a reader takes one change of many without a build, and only as they saw it.
- Good, because the git diff stays the record of what was taken.
- Bad, because a change that waits goes with `cargo clean`, and has to be drawn again.
- Bad, because the format has two copies, which one test holds together.
- Neutral, because `FLUI_READBACK_DUMP_DIR` and its three pictures stay for CI's artifact.

### Confirmation

- The writer: `foundation_it`'s `pending_references`.
- The bytes: `a_frame_that_differs_leaves_the_file_a_bless_writes` (`flui-painting`),
  `a_layout_that_differs_leaves_the_file_a_bless_writes` (`flui-testing`),
  `taking_a_change_writes_its_bytes_over_that_file_alone` (`flui-cli`).
- One format: `what_a_hold_leaves_is_read_whole`.
- What is refused: `a_change_of_what_the_hold_read_is_out_of_date`,
  `a_directory_that_became_a_link_out_is_not_written_through`,
  `a_candidate_that_is_not_what_the_test_left_is_not_taken`, `a_record_no_hold_writes_is_not_read`,
  `a_file_that_cannot_be_written_leaves_the_change_as_it_was`.
- Nobody there: `a_review_without_a_reader_lists_what_waits_and_fails`.
- Leftovers: `a_run_says_what_waits_and_drops_none`, `what_no_one_can_want_is_cleared_and_no_other_change`,
  `a_slot_that_cannot_be_removed_is_a_change_no_longer`,
  `a_slot_whose_change_was_taken_away_is_neither_shown_nor_kept`, `a_review_clears_what_no_one_can_take`,
  `what_waits_for_a_file_of_cargos_directory_is_not_of_the_workspace`,
  `a_full_store_drops_what_was_left_for_directories_that_are_gone`.
- In between: `what_changes_while_a_change_is_taken_stops_it`, `a_first_reference_is_put_over_no_other`,
  `no_directory_is_made_and_nothing_staged_through_a_link_out`.

## Pros and cons of the options

### 1. One store in cargo's directory

- Good, because every kind is listed, shown and taken by the same code.
- Bad, because a change whose test is gone waits until a person refuses it (§4).

### 2. Run again with a bless for one reference

Playwright (https://playwright.dev/docs/test-snapshots) and Compose's screenshot tests
(https://developer.android.com/studio/preview/compose-screenshot-testing) take a change this way.

- Good, because nothing is stored.
- Bad, because it writes what the new run draws, which nobody looked at, after a build.

### 3. The candidate beside the reference

`insta` (https://insta.rs/docs/cli/) and Flutter's `failures/` directory
(https://api.flutter.dev/flutter/flutter_test/LocalFileComparator-class.html) do so.

- Good, because the files are next to each other.
- Bad, because what waits is found by walking all sources, and is committed unless each project ignores it.

### 4. `cargo insta`

- Good, because its keys and habits are known; the three keys here are its keys.
- Bad, because it is a second program to install, and knows neither an adapter nor a picture.

### 5. A local page

- Good, because it shows pictures.
- Bad, because it is a server any page may post to, and a browser, for what three keys do.

## More information

What is left of the review for a model and for a person who wants the pictures side by side is in the
driver's spec, over the same store.
