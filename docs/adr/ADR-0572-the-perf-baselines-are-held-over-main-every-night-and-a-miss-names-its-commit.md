# ADR-0572: The perf baselines are held over main every night, and a miss names its commit

- **Status:** Accepted (2026-12-29)
- **Date:** 2026-12-29
- **Revised:** 2026-12-30 (§3: a scenario is sought from the last commit that wrote its file; §4: the
  instructions that moved are in the issue, and the largest move stands first)
- **Supersedes:** [ADR-0396](ADR-0396-a-perf-scenario-is-one-workload-every-instrument-measures-and-its-costs-are-a-file-beside-it.md)
  §2 and §3 only for when `perf.yml` runs: on a schedule over main as well as on request. What a
  file holds, who blesses which line and the allowances stand.
- **Related:** [ADR-0493](ADR-0493-a-merge-runs-the-pull-requests-gate-and-the-full-lane-reads-main-on-a-schedule.md)
  (main is read on a schedule, and a pull request's gate is a closed list);
  [ADR-0331](ADR-0331-a-pull-request-names-every-expectation-it-edits.md) (a moved baseline is an
  expectation its pull request names)
- **Sources:** the rustc developer guide, "Performance testing" (every merge is measured and the
  bot comments on the pull request that moved a count), read 2026-12-29; `flutter/flutter`
  `docs/infra/Dashboards.md` (benchmarks per commit, read on a dashboard); Zed's
  `docs/performance` (profilers a developer runs, no comparison between commits)

## Context and problem statement

ADR-0396 made every perf gate a deterministic count in a file beside its scenario, and left the
check to a `perf.yml` run someone asks for. Nobody is asked to ask, so the files stop describing
main:

| Fact | Value |
|---|---|
| Runs of `perf.yml` over main, 2026-12-24 to 2026-12-29 | none; the last one was on 2026-12-23 |
| What a bless on 2026-12-29 moved | 104 files, with more than a hundred counts risen |
| One of the rises | a filter over 3 000 rows asked for 2 522 305 bytes against 972 961 in its file, for days, until two later changes cut it by reading a heap profile |
| Finding the commits of those rises | by hand, a build on both sides of each suspect |
| `perf-counts` on a warm build | 3.5 minutes of one runner |
| `perf-gates` | 14 minutes of one runner |

A rise that waits for a bless is found by whoever blesses next, in a range of a hundred merges,
and by then the code on top of it has moved. The question is when the files are checked without a
person asking, and who is told what.

## Decision drivers

- A pull request's gate is a closed list, and no merge waits for a perf run (ADR-0493 §3).
- The counts are exact: one build counts the same on every run, so the first commit at which a
  count differs exists and a search finds it without statistics.
- A report that names a range of a day's merges is read by nobody. One that names a commit is
  read by its author.
- Runner minutes are shared with every open pull request.

## Considered options

1. Keep the runs on request.
2. Run `perf-counts` in the pull request's `test` job.
3. Run `perf.yml` on every push to main, as rustc measures every merge.
4. Run `perf.yml` over main every night, and after a miss search the day's commits by halves.
5. A hosted service that measures every pull request (CodSpeed).

## Decision

Chosen option: 4, because it names the commit at the price of one short run a night, and spends
more only on a night with a miss.

### §1. A schedule over main

`perf.yml` runs both jobs over main every night, and on request as before. A branch that means to
move a count still runs the workflow on itself and commits the files (ADR-0396 §3).

### §2. A check leaves a record of what it found

In `check` mode with `FLUI_PERF_OUT` set, `flui_testing::perf::Baselines` writes
`<scenario>.check` beside the scenario's record: the differences the check fails on, one a line,
and an empty file when it passes. A commit whose run leaves no such file did not build, did not
reach its holds, or is older than the record, and a reader of the directory treats it as not
judged, never as passing.

### §3. A miss over main is searched to its commit

When `perf-counts` fails over main, the job runs `tools/perf-culprit.sh` up to its own commit, on
its own warm build. A scenario is sought from the later of two commits: the last run over main whose
`perf-counts` passed, and the last commit that wrote the scenario's file, since a run is held to
the file its commit has. With the run that passed alone, one red night would leave every later one
a range that begins before the files it is judged by. The script runs the check at the middle
commit and halves the range on what the `.check` files say; a commit with no record of a scenario
sought bounds the range from neither side. One run answers for every scenario sought, so several
scenarios moved by several commits share the runs. It spends at most 16 runs and reports what it
narrowed no further as a range. The instructions of `perf-gates` are reported without a search: a
run there is a release build under callgrind.

### §4. One issue says what moved

The `report` job keeps the issue "Perf counts moved on main" through
`.github/actions/tracking-issue`: a red night opens it or comments on it with what each scenario of
either job missed (`tools/perf-missed.sh`: the largest move first, in percent)
and the commits found, each with its subject, so the pull request it came from is
linked; a night that holds every file closes it. The answer to the issue is a fix in the commit's
area or a bless that names the rise (ADR-0331).

### Consequences

- Good, because a rise is reported within a day with the commit that brought it, the counter, and
  the value on both sides.
- Good, because a night that holds every file costs under 20 runner minutes, and no pull request
  or merge runs anything new.
- Bad, because a count is wrong on main for up to a day before the report, and the pull request
  that moved it has merged by then.
- Bad, because a night with a miss can hold one runner for up to three hours.
- Neutral, because a pull request that changes what a frame does still has to run `Perf` on its
  branch to bless, or the next night reports it.

### Confirmation

- `tools/perf-culprit.test.sh`, run by the `checks` job: the first commit of one and of several
  scenarios, a file written inside the range, a miss older than it, a commit with no record of a
  scenario, which is not read
  as clear of it, the bound on runs and what is reported once they are spent.
  `tools/perf-missed.test.sh` beside it: the order of the list and its end.
- `a_check_records_the_differences_it_fails_on` in `crates/flui-testing/src/perf/baseline.rs`.
- `perf.yml`: the `schedule` trigger, the step "The commit that moved each count" and the `report`
  job, which actionlint and zizmor read in the `checks` job.

## Pros and cons of the options

### 1. On request

- Good, because it costs nothing until asked.
- Bad, because of the table above: five days, more than a hundred rises, each traced by hand.

### 2. In the pull request's gate

- Good, because the pull request that moves a count fails, which is what ADR-0396 first wanted.
- Bad, because every pull request that changes what a frame does must bless before it is green,
  two pull requests green apart fail main together on one file, and the gate is a closed list
  that grows only at the owner's word.

### 3. On every push to main

- Good, because the failing run is the commit, with no search.
- Bad, because main takes fifty to ninety merges a day and each run builds the workspace's tests for
  its commit: several hundred runner minutes a day to learn what one search of seven runs learns on
  the nights that need it.

### 4. Every night, and a search after a miss

- Good, because of the consequences above.
- Bad, because the search is a script the repository owns, with its tests.

### 5. A hosted service

- Good, because it comments on the pull request with a history and a flame graph.
- Bad, for the reasons ADR-0396 gives: the gate would depend on an outside service whose
  benchmarks know nothing of a frame's work counters.

## More information

rustc measures every merge and its bot comments on the pull request; that is option 3 with a
dedicated machine. Flutter records benchmarks per commit on a dashboard that a person reads, and
Zed documents profilers and no comparison between commits. Revisit §1 if a day's merges grow so
that a search no longer fits its 16 runs, and §3 for `perf-gates` if instruction misses come
often enough to want their commit named.
