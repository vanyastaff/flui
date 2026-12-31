# profiler: design

The decisions that outlive the feature are in
[ADR-0603](../../../adr/ADR-0603-a-window-keeps-one-time-line-of-its-owners-work-while-a-perf-span-asks.md):
where the work of single nodes is recorded, who owns it and how it is read, and in
[ADR-0625](../../../adr/ADR-0625-a-saved-time-line-is-a-chrome-trace-the-driver-writes-and-reads-back-as-it-was.md):
the file.

## The parts

| Part | Where | What it does |
|---|---|---|
| The track | `flui_foundation::work_track` | a ring of 16-byte events, its subjects, its segments |
| The writers | `flui-view` (build), `flui-rendering` (layout, paint), `flui-runtime` (phases) | four places, ADR-0603 §2 |
| The journal of frames | `flui-runtime`, through `FrameSink` | what became of each segment's frame, and the engine's sets, in the order learned |
| Reading | `flui-protocol` `perf.start { timeline }`, `perf.read`; `flui-runtime` `agent_perf` | three journals |
| The time line of a client, and its file | `flui_driver::time_line` | the journals joined, added up, written and read |
| The screen | `tools/flui-inspector` | the tab of the time line, the tables of a range, a saved file |
| The sum | `flui_driver::time_line` (`perf.explain`) | what a span comes to, for a model (ADR-0603 §7) |

## The screen

The tab holds, top to bottom: the strip of frames the inspector already has, used to choose a
range; tracks on one time axis (owner thread as nested bars, raster steps, GPU passes, input, heap
and GPU memory as lines); and tables for the chosen range: the frames by their slowest stage with what kept each, a
summary by kind, the subjects by own
time, the tree of calls, the list of events. A bar and a row lead to the view's creation site.

## Order of work

Each task of `tasks.md` is one pull request. The inspector reads only what a merged task serves, so
`main` works after each.
