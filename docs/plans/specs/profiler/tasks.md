# profiler: tasks

- **Status:** the owner chose "the full profiler" on 2026-12-30 and did not ask to approve the plan.
  P1 to P7 are done. P8 waits for a case that the tables of P4 leave unexplained.
- **Design:** [design.md](design.md); requirements: [requirements.md](requirements.md)

| Task | State | Depends on |
|---|---|---|
| P1. The whole frame in the inspector: raster, GPU time, memory in `window.frame` | done | none |
| P2. The track, its writers, `perf.start { timeline }`, `perf.read`, the journal of frames | done | P1 |
| P3. The tab of the time line with its tracks | done | P2 |
| P4. Tables for a range: subjects by own time, call tree, event list, a summary by kind | done | P3 |
| P5. Tracks of memory, GPU passes by label and input | done | P3 |
| P6. Saving and opening a file, `flui inspect --profile` | done | P3 |
| P7. Findings, also as JSON for `flui mcp` and `flui check`: the table "Slowest", `perf_explain`, `longest` of a late step | done | P4 |
| P8. Function stacks from a sampler | open, only if P4 proves too coarse | P4 |

## P2: traps the design reads found

Each is checked when the named test or the commented line is at `HEAD`.

- [x] A build is a pair of calls, not a guard, and a build that panics returns before `built`
  → `a_build_that_returns_no_views_writes_its_event`; one whose panic is recovered into an error
  view: `a_build_that_panics_writes_its_event`.
- [x] A span with `views: 0` holds no profile, so `BuildProfiles::start` reads no clock
  → `a_track_alone_times_the_builds`.
- [x] `paint` of a node also runs for `RecordedFor::Measure`
  → `a_paint_that_only_measures_writes_no_event`.
- [x] Layout recurses through `&SubtreeArena` and `Fn` callbacks at three call sites
  → `a_parents_layout_event_spans_its_childrens`. A build a layout asks for (the child of a
  `LayoutBuilder`) runs between two layouts and not inside one
  → `a_build_a_layout_asked_for_stands_between_the_layouts_of_its_segment`.
- [x] A segment that presents nothing still worked → `a_segment_that_presents_nothing_has_its_entry`.
- [x] A sink is lent only to the pump and drained only after a submit; `perf.read` and `perf.stop`
  hold none → the doc of `FrameSink::take_frame_timings`, and the `docs/gaps.md` bullet of ADR-0603.
- [x] A raster set can arrive before its frame settles and twice for one epoch → each set is a
  fact of its own, `a_frames_raster_steps_and_gpu_passes_are_facts_of_its_epoch`.
- [x] Events count from the track's making on a raw clock; `window.frame` is on the presentation's
  clock, which a test can set → `origin_us`, and the segment's event is timed by the time line
  itself (the comment at `FrameFact::SegmentEnded` in `agent_perf/time_line.rs`).
- [x] A screen of 3000 nodes writes more events than one answer holds
  → `a_segment_longer_than_an_answer_is_read_in_parts`, which also holds the size of an answer.
- [x] A field of an agent type that a runtime path updates links the agent into every release
  binary (`docs/agents/hosts.md`) → the frame path reaches the time line only through
  `AgentSide::frame_fact` and `AgentSide::times_frames`.
- [x] `Recording` already names four other things in the tree → the type is `WorkTrack`.
- [x] The engine's inbox of sixteen sets drops its oldest uncounted → the `docs/gaps.md` bullet of
  ADR-0603 until the engine counts them.
- [x] No check in CI holds a wall-clock bar → the bench `work_track` is run by hand, and its
  numbers go into the pull request body.
- [x] A segment ends before its epoch is minted (at the submit) and before its frame number is
  known (at settlement, in another order for a queued frame) → the `submitted` and `settled` facts,
  `a_frames_facts_are_entries_in_the_order_they_were_learned`.
- [x] A span ends at `perf.stop` and with its lease, two places → the span holds the `Rc` and the
  window a `Weak`, `a_second_span_joins_the_time_line_there_is_and_it_goes_with_the_last`.
- [x] The drain credits the pump's producer → a sink serves one presentation
  (`FrameSink::take_gpu_times`), and `flui-app`'s raster slot drains by its own address
  (`raster_slot.rs`), so a set is filed with the window it was drained for.
