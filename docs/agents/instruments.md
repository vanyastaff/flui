# Instruments: which command answers which question

For an author who looks for a cause, a reader who proves a finding, and an audit. A question in the
first column is answered by its command, not by reading alone; the link says how to read the answer.

In this checkout `flui` is `cargo run -p flui-cli --`, run from the root: `… check --example counter`,
or `--package flui-gallery`. The commands that open a window need a display and a graphics adapter. In
a cloud session `apt-get install libxkbcommon-x11-0 mesa-vulkan-drivers libegl1 xvfb` gives both and
`xvfb-run -a` starts the command.

## A running application

`flui check` and `flui drive explore` start the application themselves; `inspect`, `perf views` and the
other `drive` commands read one started with `flui run --agent`.

| Question | Command |
|----------|---------|
| What is broken, slow, unreadable or leaking here, with nothing written for it | `flui check`, a report in a minute or two once it is built ([how it judges](../../crates/flui-cli/README.md#checking-an-app-in-one-run)) |
| Did my change make the application worse | `flui check --save base.json` on the merge base, `flui check --against base.json` on the change |
| Which steps break it | `flui drive explore -o <file>.rs`: the fewest steps, as a Rust test ([more](../../crates/flui-cli/README.md#finding-what-nobody-tried)) |
| Why is this frame slow | `flui inspect`, "Time line" with "Record" on: each build, layout, paint, raster step and GPU pass, then the tables "Slowest" (the late frames and what kept each), "Heaviest" and "Call tree"; "Save" keeps it in a file that `--profile` opens ([more](../../crates/flui-cli/README.md#looking-into-a-running-app)) |
| Which frames ran late and what took their time, as text | `perf_start` with `timeline: true`, what is slow, then `perf_explain`, of `flui mcp` or as `perf explain` of `flui drive session` |
| Which views rebuild, and what keeps them from being skipped | `flui perf views` ([more](../../crates/flui-cli/README.md#what-rebuilds-and-why)) |
| Did the code run, and with what values | `flui drive app trail` after the act, `flui::mark!(value)` inside a function while looking (ADR-0496) |
| Which widget, render object or layer draws this place, and why it stands off its centre | `flui inspect`; `flui drive layout explain` |
| What moved on the screen after an edit | `flui drive window layout-shifts` before the edit, and after it with `--from` the name the first answer gave |
| What breaks for a user with larger text | `flui drive audit text-scale` |
| What happened in a session or a test that failed elsewhere | `flui inspect --trace <dir>`, or `flui drive trace show <dir>` |

## The code

| Question | Command |
|----------|---------|
| Does a test notice the defect it is for | a `Red-check:` diff in its comment and `cargo run -p red-checks -- <test>` ([more](../testing.md#a-break-a-test-names)); every changed line at once: `tools/preflight.sh` |
| Does an update give what a fresh build gives | `FLUI_TEST_RECOMPUTE=1` over a crate's headless tests; [random widget trees](../testing.md#random-widget-trees) for the elements, [random scenes](../testing.md#random-scenes) for the engine, each with a range of seeds nobody has run |
| Do two threads keep their promise in every order | `Schedules` ([more](../testing.md#the-order-threads-meet-in)) |
| Did the random cases come near the state in question | `Goals` ([more](../testing.md#where-random-cases-have-to-get)) |
| At which layer does a test fail | `flui test --capture <test>` on a passing commit, `flui test <test>` on the failing one, `diff -r` of the two ([more](../testing.md#finding-the-layer-of-a-failure)) |
| Which pictures or layouts did a change move | `flui test`, then `flui test --review`, or `--review --page <file>.html` to see each before, after and marked ([more](../testing.md#what-differs-waits-for-a-review)) |
| Is the picture right on this graphics card | the engine's goldens, which any adapter is held to by likeness ([more](../testing.md#engine-goldens)) |
| Did the work or the heap use of a scenario move, and at which commit | the `perf` targets with `FLUI_PERF_BASELINE=check`; `tools/perf-culprit.sh` finds the commit ([more](../testing.md#phase-counters-and-the-perf-baseline)) |
| Which line allocates | the facade's `perf` target with `flui-testing/dhat` (same section) |

## What main already knows

The scheduled runs look for defects every night and every week. Each that fails keeps one open issue of
`github-actions[bot]`: "The full lane is red on main", "Perf counts moved on main", "Weekly run is red",
"Nightly platforms are red on main", "Fuzzing failed on main". An audit reads them first: what they
name is found already, and a lane that has been red for days hides each failure that came after.

```bash
gh api -X GET repos/vanyastaff/flui/issues -f state=open -f creator='github-actions[bot]' --jq '.[] | "\(.number) \(.title)"'
```

## What an answer does not say

- **Nothing found is not nothing there.** An exploration tells which code it reached
  (`Exploration::places`), a check which parts it could not judge. After a fix the seed that failed
  passes, so the next run takes new seeds.
- **A finding is kept as a test,** in the crate that owns the line and without the layers above it. A
  seed or a list of steps is no record: the next change of the model makes it another case.
- **A time is compared, not quoted.** `flui check` and the time line time a development build. Two
  times are compared on one machine with nothing compiling beside them; a claim that something got
  faster or slower rests on counts or on a release build.
- **A cost that rose is explained before it is blessed:** the pull request names the change that asks
  for it and what it buys. A baseline that moved because main moved belongs to a bless of its own.
