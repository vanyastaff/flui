# profiler: requirements

The owner asked for a profiler like the Performance tab of a browser: a record of what an app did,
frame by frame, with each step's duration and resources. It is built inside `flui inspect`.

## Targets

| ID | Target | Bar | Held by |
|---|---|---|---|
| R1 | A frame in the inspector is the whole frame | build, layout, paint, raster steps, GPU time, memory | done, `window.frame` (protocol 0.98) |
| R2 | A release build is measured | no `tracing` span below `INFO` is needed | ADR-0603 §2 |
| R3 | Measuring costs little | at 2000 nodes a measured frame loses about 2% of a 60 Hz budget; one check where nothing measures | the perf holder `time_line_2000_nodes`, the bench `work_track` |
| R4 | Memory is bounded | 4 MiB of events for a window, whatever the length and the number of clients | ADR-0603 §1 |
| R5 | What a client read never changes | a read asked twice answers the same | `a_read_asked_twice_answers_the_same` |
| R6 | A slow frame leads to a line of code | each event names its view or render object, a view with its creation site | ADR-0603 §2 |
| R7 | A time line is saved, opened again and opened elsewhere | `flui inspect --profile FILE`; `ui.perfetto.dev` opens the file | `a_saved_time_line_reads_back_as_it_was_written` |
| R8 | An agent reads the same findings as a person | the summary as JSON through `flui mcp` and `flui check` | task P7 |

## The API an application author writes

None for the time line: the framework writes its events. A developer marks a place of interest
with `flui::mark!`, which the trail keeps (ADR-0496). In a terminal:

```sh
flui run --agent          # the app
flui inspect              # the window with the tab of the time line
flui inspect --profile saved.json
```

## Out of scope

Function-level stacks from a sampler (P8, only if the time line proves too coarse), work off the
owner thread outside a segment, a recording that outlives its perf span.
