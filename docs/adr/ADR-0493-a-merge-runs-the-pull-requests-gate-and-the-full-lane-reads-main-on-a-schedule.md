# ADR-0493: A merge runs the pull request's gate, and the full lane reads main on a schedule

- **Status:** Accepted (2026-12-23)
- **Date:** 2026-12-23
- **Supersedes:** [ADR-0370](ADR-0370-a-pull-request-compiles-for-linux-and-every-other-target-is-mains.md)
  §2 only for the event: a push to main no longer takes the lane `full`, a schedule over main does;
  [ADR-0375](ADR-0375-before-the-first-release-a-pull-request-runs-a-fixed-gate-and-no-api-contract-gate.md)
  §1 only for the same event;
  [ADR-0376](ADR-0376-ci-decides-its-lane-in-the-workflow-and-a-pull-request-names-no-expectations.md)
  §1 and §2 only for which event takes which lane.
- **Related:** [ADR-0484](ADR-0484-a-pull-request-renders-the-documentation-with-warnings-denied.md)
  (the jobs of the gate).
- **Sources:** `pytorch/pytorch@5324316c7a29`, `gfx-rs/wgpu@a0c9d51b7b2e` and
  `mozilla-firefox/firefox@0b0e034a2d6d`, the heads of their default branches on 2026-12-23; the
  documents of Firefox, PyTorch, ChromiumOS, rust-lang, GitHub and Mergify linked inline, read the same
  day.

## Context and problem statement

Every merge started the full lane: the pull request's gate and ten more jobs, about 38 runners with
their matrices. One such run went at a time and a later merge took the place of the one that waited,
so on a working day a full lane was under way most of the time, beside the pull requests, on the
account's 40 job slots.

| Fact | Value |
|---|---|
| Finished or cancelled runs of pushes to main, 2026-12-15 to 2026-12-23 | 231: 113 cancelled when a later merge took their place, 118 run to the end |
| One run to the end | 403 runner minutes on average; 46 minutes from start to end at the median, 75 at the 90th percentile |
| The gate alone | about 44 runner minutes |
| Red ones among the 118 | 86. In 67 `doc` failed, in 20 the workspace's tests, in 2 `cargo clippy` over it, all jobs of today's gate; 64 failed something only the full lane has, 11 of them nothing else |
| Merges a day, 2026-12-15 to 2026-12-22 | 3 to 47, 191 in all; 5 on average in a four-hour window that had one, 25 in the busiest |
| The ten runs to the end from 2026-12-22 22:28 to 2026-12-23 08:00 UTC | all red, the same five jobs failed in each: `clippy`, two parts of `feature-matrix`, the two Android legs of `cross-typecheck` |
| A green pull request's run, 2026-12-22 to 2026-12-23 | 35 minutes at the median, 45 at the 90th percentile |
| One of them, its longest job 13 minutes | 31 minutes: two jobs of seconds waited 5 and 7 minutes for a runner |

Half of the merges already had no full lane of their own, and on a red day the runs of the others
repeated one answer. When does main run the checks a pull request leaves out?

## Decision drivers

- The wait for a pull request limits the work (ADR-0370), and a slot taken by main is a slot a pull
  request waits for.
- A break only the full lane sees has to show the same working day, with few merges to look in.
- Many agents branch from main and merge into it, tens of times a day, so a rule that adds a branch
  or a step to each merge is paid for each time.
- They also extend CI: a feature that brings a job of its own is small, and every pull request after
  it runs the job.
- The repository belongs to a personal account.

## Considered options

1. The full lane after every merge (the state before).
2. A `dev` branch that takes the merges with a light check or none, merged into main once a day.
3. Main takes the merges and runs the pull request's gate after each; the full lane reads main on a
   schedule.
4. A queue that runs the full lane over a batch of pull requests before it merges them.
5. Nothing after a merge; the full lane on a schedule.
6. Option 3, and a ref the full lane moves to the last commit it passed, from which branches start.
7. A merge runs the full lane when enough merges or enough time have passed since the last one, and
   the gate otherwise.

## Decision

Chosen option: 3. It costs more full lanes than a `dev` branch merged once a day, six a day at most
against one, and buys two things with them: no second branch to keep, and a break found among the
merges of four hours instead of a day's. When two green pull requests break main together, the gate
tells within two of its own runs: the one under way and the next.

### §1. Which event takes which lane

| Event | Lane |
|---|---|
| `pull_request` | `docs` or `wide`, by its changed files (ADR-0376 §1) |
| `push` to main | `wide` |
| `schedule`, every four hours, over main | `full`, or `none` when the last full lane over the same commit of main, scheduled or started by hand, passed |
| `merge_group`, `workflow_dispatch` | `full` |

`none` runs `checks`, `plan` and `ci`, the jobs of every lane, and nothing else.

Four hours is where both costs are small. Six full lanes are about 2,400 runner minutes, 4% of what
40 slots hold in a day. A red one has five merges behind it on average and 25 in the sample's busiest
window; once a day it would be 24 and 47.

A merge runs the whole gate and not its cheapest job, because each part of it broke main in the
sample: `doc` in 67 of the 118 runs, the workspace's tests in 20, `cargo clippy` in 2. It costs up to
about 2,000 runner minutes on the busiest day, less where a later merge takes the place of one that
waits. The same run saves build caches the pull requests read, which GitHub shares only from the
default branch.

A commit whose full lane failed takes `full` again on the next schedule: a runner's failure heals and
a real one stays red. A run that took `none` is no pass, nor is one started by hand on another branch,
which reports to no issue. A lookup of the earlier runs that fails takes `full` and says so in the run.
The `ci` job fails a run whose event took another lane than the table's.

Merges and full lanes wait in queues of their own. In one queue a merge would take the place of a full
lane that waits, and wait for one that runs. A run started again waits in neither, where it would take
the place of a later commit's.

### §2. Each has its own issue

A red run of a merge keeps "CI is red on main" open, a red full lane over main "The full lane is red on
main"; each links the merges since the last commit before it that was green, which are where the break
is. With one issue, the next green gate would close what the full lane had opened.

| Green run | Closes |
|---|---|
| a merge's | "CI is red on main" |
| a full lane over main, scheduled or started by hand | "The full lane is red on main"; "CI is red on main" too when its commit is still the head of main, because the full lane holds the gate |

`none` checked nothing, so it closes nothing. A run started again after main has moved on says nothing
of main and leaves both issues alone. The badge in the README follows the scheduled runs, which are
green on `none` only over a commit a full lane has passed over.

### §3. What a pull request starts is a closed list

`.github/pull-request-runs.txt` names every workflow a pull request starts with its trigger, and every
job with its matrix and its number of steps. The list grows only when the owner asks for it. A
feature's check is a test of its crate, which the gate's `test` job already runs; a check that fits no
test goes into a job the full lane or a nightly workflow already has.

A form of trigger or condition the check does not know counts as running on a pull request, so an
unusual one makes the list longer, never shorter. It does not see a step that grows, nor the steps of
a local action: a reader holds those.

Two other forms lost. A rule for readers alone was the state before, and the platform and store
workflows came to run on pull requests under it. A budget of runner minutes names the cost itself, but
a job's minutes are known only after it has run, and vary from run to run.

### Consequences

- Good, because main takes six full lanes a day at most, where a working day of merges kept one
  running most of the time.
- Good, because a day without merges after a green full lane costs none.
- Good, because a red main and a red full lane say different things: the first stops every pull
  request, the second one platform or feature.
- Good, because the diff of one file shows that a change makes every pull request pay more.
- Bad, because a break only the full lane sees shows up to four hours later than before, and its
  author is one of several. Such breaks are common, 64 of the 118 runs had one, so the red full lane
  has the rule of a red main: fixed or reverted within the hour.
- Bad, because the full lane depends on GitHub's clock, which promises neither the minute nor the
  start. This repository's last 100 scheduled runs, 2026-11-22 to 2026-12-23, all started, the latest
  17 minutes after its time.

### Confirmation

- The `ci` job of `.github/workflows/ci.yml` fails a run whose event may not take its lane by §1's
  table.
- `tools/main-runs.sh` holds when a schedule takes `none`, and §2: the titles, what a green run closes,
  where the link of a red one starts. `tools/main-runs.test.sh` holds its cases, in the `checks` job.
- `tools/pull-request-runs.sh --check`, in the same job, fails where the workflows and §3's list
  differ; `tools/pull-request-runs.test.sh` holds what counts.
- No check holds the two queues: the concurrency group is one expression of `ci.yml`, with its reason
  beside it.

## Pros and cons of the options

### 1. The full lane after every merge

- Good, because in a quiet hour the red run names its one merge.
- Bad, because of the measurements above: on a working day it covers several merges anyway.

### 2. A `dev` branch merged into main once a day

- Good, because main holds only what passed. Firefox works so: patches land in
  [autoland](https://source.firefox.dev/docs/glossary/index.html), whose changes reach the main
  branch once CI is green.
- Good, because it costs one full lane a day.
- Bad, because the daily merge waits for a green full lane, and in the sample it would have waited
  through ten red runs, with a day of merges on top of the break.
- Bad, because every open pull request, worktree and tool that names main moves to another branch,
  and an urgent fix takes two merges.

### 3. The gate after a merge, the full lane on a schedule (chosen)

- Good, because PyTorch runs its slow jobs so: over main every four hours on weekdays
  ([`pytorch/pytorch@5324316c7a29 .github/workflows/periodic.yml`](https://github.com/pytorch/pytorch/blob/5324316c7a29feae561b60bc704624faa2e6946b/.github/workflows/periodic.yml),
  `on.schedule`).
- Bad, because of the Consequences above.

### 4. A queue that batches pull requests

- Good, because main is never red. rust-lang/rust merges so: a
  [rollup](https://forge.rust-lang.org/release/rollups.html) of ten to twenty pull requests takes one
  full run before the merge.
- Bad, because every merge then waits for a full lane, 46 minutes at the median, and for the
  batch's other pull requests when one of them fails.
- Bad, because GitHub offers its
  [merge queue](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-a-merge-queue)
  to repositories an organization owns. A hosted one such as
  [Mergify](https://mergify.com/learn/merge-queue/) serves a personal account, and holds the right to
  merge into main.

### 5. Nothing after a merge

- Good, because it takes the fewest runners. wgpu has no run for a merge: pull requests, and one
  scheduled run a day
  ([`gfx-rs/wgpu@a0c9d51b7b2e .github/workflows/ci.yml`](https://github.com/gfx-rs/wgpu/blob/a0c9d51b7b2e08407b077462542eecdcc1e4a934/.github/workflows/ci.yml),
  `on`).
- Bad, because two pull requests that break main together show up to four hours later, and every
  pull request opened in between is red for it.

### 6. A ref at the last commit the full lane passed

- Good, because a branch starts from a commit known to be whole. PyTorch keeps
  [`viable/strict`](https://docs.pytorch.org/docs/main/community/viable_strict.html) so, moved along
  main once the tests that block it pass, and ChromiumOS calls such a commit the
  [last known good revision](https://www.chromium.org/chromium-os/developer-library/glossary/).
- Bad, because a pull request here is checked on its merge with main, so a branch from an older
  commit meets main's break all the same, with more to merge.
- Bad, because what the full lane finds beyond the gate is another platform or a feature set, which
  does not stop a branch that builds for Linux.
- Neutral, because it stands beside option 3 and changes nothing in it. It is worth its step once
  something is published from main, a nightly build for one.

### 7. A full lane by the number of merges or the time since the last

- Good, because it bounds the merges behind a red one and needs no clock of GitHub's. Firefox runs
  everything on every twentieth push or after four hours, whichever comes first
  ([`mozilla-firefox/firefox@0b0e034a2d6d taskcluster/gecko_taskgraph/util/backstop.py`](https://github.com/mozilla-firefox/firefox/blob/0b0e034a2d6d128cd8f3a27dd28548a61cae1e77/taskcluster/gecko_taskgraph/util/backstop.py),
  `is_backstop`).
- Bad, because only a merge starts it: a day's last merges, or a commit whose full lane failed on a
  runner, wait for the next day's first merge.
- Bad, because the gates of the merges behind it wait for its 46 minutes, or it needs a run of its own.
- Neutral, because the bound on merges can join the schedule later without changing §1's other lines.

## More information

The interval is one line, the `cron` of `ci.yml`. Revisit it when full lanes stay green for weeks (a
longer one), or when a red one regularly has more merges behind it than its log can tell apart (a
shorter one, or option 7's bound beside it). A scheduled run that GitHub drops more than once brings
option 7 back.

Choosing the full lane's jobs by the paths a merge changed is not among the options: a lane is one set
of jobs whatever the diff touches (ADR-0375), and a job left out by a wrong path rule looks green.
