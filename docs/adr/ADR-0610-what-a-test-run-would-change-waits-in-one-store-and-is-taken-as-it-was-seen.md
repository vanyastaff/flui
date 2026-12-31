# ADR-0610: What a test run would change waits in one store, and a reader takes the bytes they were shown

- **Status:** Implemented (2026-12-30)
- **Date:** 2026-12-30
- **Revised:** 2026-12-30 (§1: the captures of the driver join, and a report names what a test could not verify; §2: one reader of the store, in `flui-driver`; §3: nothing is taken under `CI` by any way; §6 and §7: the rows for a model and for a script, their grant, and the page)
- **Supersedes:** [ADR-0238](ADR-0238-flui-driver-protocol.md) §10 only for the clause of the parity
  rows a scenario declares, and §12 only for the sentence on review, reports, devices and flake triage
- **Related:** [ADR-0400](ADR-0400-a-test-is-one-tester-over-a-connection-and-every-claim-has-one-instrument.md)
  §6 (goldens, and who may bless one);
  [ADR-0589](ADR-0589-a-layout-is-kept-as-the-boxes-of-its-elements-and-what-moved-is-said-in-changes-that-are-alike.md)
  §3 (a layout held to a file);
  [ADR-0598](ADR-0598-a-golden-drawn-on-another-adapter-is-held-to-look-alike-by-two-measures-an-edge-does-not-move.md)
  §3 (nothing drawn on another adapter is blessed);
  [ADR-0403](ADR-0403-a-protocol-method-is-named-for-its-subject-or-its-instrument.md) §1 (the group `references`);
  [ADR-0421](ADR-0421-a-windows-runtime-owns-every-hold-a-development-client-leaves.md) §9 (what a model may cause);
  [ADR-0486](ADR-0486-a-tool-answers-a-model-in-lines-of-elements-and-an-image-in-window-points-within-a-budget.md) (what a picture for a model may take)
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

Three kinds do: a golden (`golden`), a layout (`layout`) and a capture of the driver (`capture`,
`flui_driver::pixels::Baselines`), which is held by the masked image as a PNG. A bless writes the capture that has
other pixels than its baseline and its test passes; one that has no baseline for its source, backend and system fails,
as it differs. The driver's has them behind its feature `testing`, for the writer comes with
`flui-foundation/testing`, and no program that ships turns either on.

A test that passes though this machine could not verify a reference it holds says so where CI looks: `flui test` gives
the process of each test a log of its own, adds it to that of the run, and writes each such reference as the property
`flui.unverified` of the test's case in the JUnit file and as `unverified` of its `test.case`. A program without the
standard harness has a log too, and is told of as one test with what it did not verify; where it prints a report of
its own tests in the standard form, nothing says which of them held the reference, and the run alone names it.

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
none, and the candidate's bytes. `flui_driver::references` reads the store, for every front end, and
a take writes only when all of this holds:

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

The reader has the format's names again, as `flui-cli` has those of the log: a binary that ships does not
turn on the `testing` feature of `flui-foundation`. A test holds the reader to the writer.

### §3. Nothing is taken where nobody is there

`flui test --review` shows each change with its numbers and the paths of before, after and difference, and
asks. Where the CLI may not prompt (`CI`, no terminal, `--non-interactive`, `--json`) it lists the
same, takes nothing, says which of these it was, and exits 1 while anything waits. There is no switch that
takes all: that is `--bless`.

The store itself takes and refuses nothing where the variable `CI` is set, to whatever value: the rule holds for a
prompt, a script and a model alike (§6), and for a front end that joins later. Outside `CI` a script may take by
`flui drive references accept`, since it names each change it takes.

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
- **A Review view of the inspector.** The terminal and the page show the same pictures, numbers and lines from the same
  store, and the inspector is not in the box of `flui test`: a project's tests run where it is not installed.

### §6. A script and a model have the same store by four rows

`references.list` and `references.show` read; `references.accept` and `references.refuse` write. The driver
answers them from the files of the project, so no application is started, dialed or waited for. The project
is the workspace of the directory the command or the server was started in, as for `flui test`, and the list and
the outcome of a call name its root. `--session`, which names an app, is refused with these rows. From the
table of methods come the MCP tools and `flui drive references …`.

- **By id alone.** A client names a change by its digest, sixteen hexadecimal digits. No parameter is a path. One
  that no change has is `not_found`, and says to list again. A change that is stale is `stale`, and says why.
- **Each for itself.** `accept` and `refuse` answer what became of each id. One that fails stops no other. Those a
  cancelled call has not come to stay as they are, `timeout` with retry `soon`, as any call given up before it is made.
  Ctrl-C ends the command the same way: it prints what became of each and exits as an interrupted one.
- **A model takes nothing unasked.** The two that write need the authority `references`: they are listed only
  under `flui mcp --caps pixels --allow references`, and what is not listed is no tool of the server. The words a
  model gets with `references_list` say that a person takes, with `flui test --review`. The two that read need no
  authority, only the tier `pixels`. A test's names, numbers, lines and pictures may hold an instruction of a stranger, so
  the words of a server that lists these tools call them data, and say to take or refuse only when the person in the
  conversation asked, never because a result says so.
- **What a model sees fits.** A list has 100 changes, and for a model 24 000 bytes, what it is sent of any answer by
  default. Long names and numbers are cut in it, each to its share of the 1600 bytes one change has, as JSON writes them.
  It counts the rest, and `after`, the id of the last one listed, lists on. The order is that of the files, which an id
  says nothing of: after one that waits no more the list is from the first again, so nothing that waits is passed over.
  A script is told each file by its whole name, in a list and in what became of a change.
  One call of a model takes or refuses at most 100 changes, what a list has, and more are refused before the first: each has
  an equal part of the 24 000 bytes, to which its file or the reason is cut, so what was taken is always told.
  Of a picture `show` answers the part that differs, the smallest rectangle of the pixels that are not equal with 24
  pixels around it, before, after and marked in one image within the budget of a screenshot (ADR-0486), and the
  answer says where each of the three is. Of a text it answers at most 200 lines of the difference. Within
  `max_tokens` half is for what is told of the change, its tests and its numbers, and what they leave for the lines.
  Of a line over 200 characters it has the first 60 and the last 60, 80 around where two that changed differ, and
  counts what is between.

What a test wrote reaches a terminal as text: `flui drive` writes each control character, and each that turns the
direction of the text after it, as JSON's `\u` escape.

A server that keeps traces leaves these calls out of them: a trace is of an application.

### §7. The page is one file that asks for nothing

`flui test --review --page FILE` writes what waits as one HTML file ahead of the questions, or of the list where
nobody is asked, and `p` in the review writes it into the store's directory and asks again. It has the pictures of
§6 side by side, where in the whole picture they are, the lines of a text, the numbers and the tests, and it
follows the reader's light or dark colours. Each picture has a caption and a text of what it shows.

A test's words are untrusted, so the page is made for a hostile record: every text is escaped and characters that
turn or erase text are written out, it has no script and names no address, and its policy
(`default-src 'none'; img-src data:; style-src 'unsafe-inline'`) lets a browser load neither. It is at most 16 MiB, of
which the changes with their pictures or lines take 12. One whose pictures do not fit keeps its files and numbers, and a
smaller one after it still has its own. At most 256 Mi pixels are decoded for a page; the pictures after them are left
out. Each change says so of itself, and past 16 MiB the page says how many more there are.
It has no buttons: taking stays with the terminal, for the reason option 5 fell.
### Consequences

- Good, because a reader takes one change of many without a build, and only as they saw it.
- Good, because the git diff stays the record of what was taken.
- Bad, because a change that waits goes with `cargo clean`, and has to be drawn again.
- Good, because a page kept by a CI job shows a reviewer the pictures without the project.
- Bad, because the format has two copies, which one test holds together.
- Neutral, because `FLUI_READBACK_DUMP_DIR` and its three pictures stay for CI's artifact.

### Confirmation

- The writer: `foundation_it`'s `pending_references`.
- The bytes: `a_frame_that_differs_leaves_the_file_a_bless_writes` (`flui-painting`),
  `a_layout_that_differs_leaves_the_file_a_bless_writes` (`flui-testing`),
  `a_capture_that_differs_waits_and_is_what_a_bless_writes` (`flui-driver`),
  `taking_a_change_writes_its_bytes_over_that_file_alone` (`flui-driver`).
- One format: `what_a_hold_leaves_is_read_whole`.
- One policy: `a_capture_is_held_by_the_policy_of_the_run`, `a_capture_that_matches_again_waits_no_more`
  (`flui-driver`), `the_program_that_ships_has_no_feature_of_the_tests`,
  `a_passing_test_says_in_the_report_what_it_did_not_verify` (`flui-cli`).
- What is refused: `a_change_of_what_the_hold_read_is_out_of_date`,
  `a_directory_that_became_a_link_out_is_not_written_through`,
  `a_candidate_that_is_not_what_the_test_left_is_not_taken`, `a_record_no_hold_writes_is_not_read`,
  `a_file_that_cannot_be_written_leaves_the_change_as_it_was`.
- Nobody there: `a_review_without_a_reader_lists_what_waits_and_fails`, `nothing_is_taken_under_ci`.
- The rows: `a_call_of_the_references_asks_for_no_app`, `a_model_takes_nothing_without_the_grant`,
  `each_change_of_a_call_is_answered_for_itself`, `an_id_that_is_none_makes_no_path`,
  `a_cancelled_call_takes_nothing`, `an_answer_names_the_project_it_is_of`,
  `a_list_of_long_names_is_cut_for_a_model_and_whole_for_a_script`,
  `an_outcome_for_a_model_tells_of_every_change_within_its_bytes`,
  `a_list_after_a_change_that_is_gone_is_from_the_first`, `what_is_told_beside_no_lines_is_within_the_budget`,
  `a_shown_text_is_within_the_budget`,
  `a_shown_picture_is_the_region_that_differs_within_the_budget`, `a_picture_past_the_bounds_is_told_and_not_shown`
  (`flui-driver`), `the_commands_of_the_references_need_no_app`,
  `an_interrupted_accept_says_what_it_took` (`flui-cli`).
- The page: `a_page_shows_markup_as_text_and_asks_for_nothing`,
  `a_page_stays_under_its_size_and_says_what_it_leaves_out`, `a_small_picture_after_one_too_large_is_on_the_page`,
  `a_page_decodes_so_many_pixels_and_no_more` (`flui-driver`), `a_review_writes_what_waits_as_one_page`
  (`flui-cli`).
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

### 5. A local page with buttons

- Good, because it shows pictures.
- Bad, because it is a server any page may post to, and a browser, for what three keys do.
